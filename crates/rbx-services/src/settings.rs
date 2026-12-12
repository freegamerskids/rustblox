//! The client's persistent user settings (`UserGameSettings`).
//!
//! The official desktop client keeps one `GlobalBasicSettings_13.xml`
//! document per installation. Its shape is an ordinary Roblox XML model with a
//! single `UserGameSettings` item whose `<Properties>` block holds typed
//! values. [`SettingsStore`] reads and writes that format, keeps the values a
//! client session mutates, and records an ordered change list so the script
//! layer can fire the matching property signals.
//!
//! The store is dependency-free apart from `quick-xml`; it is dom-independent
//! and never talks to the script host. `docs/spec/settings.md` documents the
//! file format, the defaults and the persistence rules.

use std::borrow::Cow;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

/// The file name the official desktop client uses inside its data directory.
pub const SETTINGS_FILE_NAME: &str = "GlobalBasicSettings_13.xml";

/// The referent written for the single settings item.
const SETTINGS_REFERENT: &str = "RBX00000000000000000000000000000001";

/// The value kind of one settings property, matching its XML element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsValueKind {
    /// `<bool>`.
    Bool,
    /// `<int>` or `<int64>`.
    Int,
    /// `<float>` or `<double>`.
    Float,
    /// `<token>`; the numeric value of an enum item.
    Token,
    /// `<Vector2>` with `<X>` and `<Y>` children.
    Vector2,
    /// `<string>`.
    String,
}

impl SettingsValueKind {
    /// The XML element name this kind is written with.
    pub const fn xml_name(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Float => "float",
            Self::Token => "token",
            Self::Vector2 => "Vector2",
            Self::String => "string",
        }
    }
}

/// One settings value.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsValue {
    /// A boolean.
    Bool(bool),
    /// A signed integer.
    Int(i64),
    /// A single-precision float.
    Float(f32),
    /// An enum item value.
    Token(u32),
    /// A two-component vector.
    Vector2([f32; 2]),
    /// A string.
    String(Cow<'static, str>),
}

impl SettingsValue {
    /// Builds a boolean value.
    pub const fn bool(value: bool) -> Self {
        Self::Bool(value)
    }

    /// Builds an integer value.
    pub const fn int(value: i64) -> Self {
        Self::Int(value)
    }

    /// Builds a float value.
    pub const fn float(value: f32) -> Self {
        Self::Float(value)
    }

    /// Builds an enum token value.
    pub const fn token(value: u32) -> Self {
        Self::Token(value)
    }

    /// Builds a vector value.
    pub const fn vector2(x: f32, y: f32) -> Self {
        Self::Vector2([x, y])
    }

    /// Builds a string value from an owned or static string.
    pub fn string(value: impl Into<Cow<'static, str>>) -> Self {
        Self::String(value.into())
    }

    /// The value's kind.
    pub const fn kind(&self) -> SettingsValueKind {
        match self {
            Self::Bool(_) => SettingsValueKind::Bool,
            Self::Int(_) => SettingsValueKind::Int,
            Self::Float(_) => SettingsValueKind::Float,
            Self::Token(_) => SettingsValueKind::Token,
            Self::Vector2(_) => SettingsValueKind::Vector2,
            Self::String(_) => SettingsValueKind::String,
        }
    }

    /// The boolean, when this is one.
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// The integer, when this is an integer token or float with an exact
    /// integer value.
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            Self::Token(value) => Some(i64::from(*value)),
            _ => None,
        }
    }

    /// The number, when this is numeric.
    pub fn as_float(&self) -> Option<f32> {
        match self {
            Self::Int(value) => Some(*value as f32),
            Self::Float(value) => Some(*value),
            Self::Token(value) => Some(*value as f32),
            Self::Bool(_) | Self::Vector2(_) | Self::String(_) => None,
        }
    }

    /// The vector, when this is one.
    pub const fn as_vector2(&self) -> Option<[f32; 2]> {
        match self {
            Self::Vector2(value) => Some(*value),
            _ => None,
        }
    }

    /// The string, when this is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value.as_ref()),
            _ => None,
        }
    }
}

/// One known `UserGameSettings` property.
#[derive(Debug, Clone)]
pub struct SettingsProperty {
    /// The property name used by scripts and by the XML document.
    pub name: &'static str,
    /// The value kind.
    pub kind: SettingsValueKind,
    /// The value a fresh profile starts with.
    pub default: SettingsValue,
    /// Whether the property is written to `GlobalBasicSettings_13.xml`.
    pub serialized: bool,
    /// The `Enum` type of a token property, when it has one.
    pub enum_name: Option<&'static str>,
}

/// Every property the client exposes through `UserGameSettings`.
///
/// The order is the order of the settings page groups (audio, camera,
/// movement, graphics, accessibility, VR, chat) and is also the order the
/// writer uses.
pub static PROPERTIES: &[SettingsProperty] = &[
    SettingsProperty {
        name: "MasterVolume",
        kind: SettingsValueKind::Float,
        default: SettingsValue::Float(0.5),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "VoiceChatVolume",
        kind: SettingsValueKind::Float,
        default: SettingsValue::Float(1.0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "PartyVoiceVolume",
        kind: SettingsValueKind::Float,
        default: SettingsValue::Float(1.0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "HapticStrength",
        kind: SettingsValueKind::Float,
        default: SettingsValue::Float(1.0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "GamepadCameraSensitivity",
        kind: SettingsValueKind::Float,
        default: SettingsValue::Float(1.0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "MouseSensitivity",
        kind: SettingsValueKind::Float,
        default: SettingsValue::Float(1.0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "MouseSensitivityFirstPerson",
        kind: SettingsValueKind::Vector2,
        default: SettingsValue::Vector2([1.0, 1.0]),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "MouseSensitivityThirdPerson",
        kind: SettingsValueKind::Vector2,
        default: SettingsValue::Vector2([1.0, 1.0]),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "CameraMode",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(0),
        serialized: true,
        enum_name: Some("CustomCameraMode"),
    },
    SettingsProperty {
        name: "CameraYInverted",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "IsUsingCameraYInverted",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: false,
        enum_name: None,
    },
    SettingsProperty {
        name: "IsUsingGamepadCameraSensitivity",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: false,
        enum_name: None,
    },
    SettingsProperty {
        name: "ComputerCameraMovementMode",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(0),
        serialized: true,
        enum_name: Some("ComputerCameraMovementMode"),
    },
    SettingsProperty {
        name: "ComputerMovementMode",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(0),
        serialized: true,
        enum_name: Some("ComputerMovementMode"),
    },
    SettingsProperty {
        name: "ComputerCameraMovementChanged",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "ComputerMovementChanged",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "TouchCameraMovementMode",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(0),
        serialized: true,
        enum_name: Some("TouchCameraMovementMode"),
    },
    SettingsProperty {
        name: "TouchMovementMode",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(0),
        serialized: true,
        enum_name: Some("TouchMovementMode"),
    },
    SettingsProperty {
        name: "TouchCameraMovementChanged",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "TouchMovementChanged",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "ControlMode",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(1),
        serialized: true,
        enum_name: Some("ControlMode"),
    },
    SettingsProperty {
        name: "RotationType",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(0),
        serialized: true,
        enum_name: Some("RotationType"),
    },
    SettingsProperty {
        name: "SavedQualityLevel",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(0),
        serialized: true,
        enum_name: Some("SavedQualitySetting"),
    },
    SettingsProperty {
        name: "GraphicsQualityLevel",
        kind: SettingsValueKind::Int,
        default: SettingsValue::Int(0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "QualityResetLevel",
        kind: SettingsValueKind::Int,
        default: SettingsValue::Int(0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "GraphicsOptimizationMode",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(1),
        serialized: true,
        enum_name: Some("GraphicsOptimizationMode"),
    },
    SettingsProperty {
        name: "MaxQualityEnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "Fullscreen",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "StartMaximized",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "StartScreenPosition",
        kind: SettingsValueKind::Vector2,
        default: SettingsValue::Vector2([20.0, 20.0]),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "StartScreenSize",
        kind: SettingsValueKind::Vector2,
        default: SettingsValue::Vector2([800.0, 600.0]),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "FramerateCap",
        kind: SettingsValueKind::Int,
        default: SettingsValue::Int(-1),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "PreferredTransparency",
        kind: SettingsValueKind::Float,
        default: SettingsValue::Float(1.0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "ReducedMotion",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "PreferredTextSize",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(1),
        serialized: true,
        enum_name: Some("PreferredTextSize"),
    },
    SettingsProperty {
        name: "StudioPreferredTextSize",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(1),
        serialized: false,
        enum_name: Some("PreferredTextSize"),
    },
    SettingsProperty {
        name: "UIScaleMultiplierHundredths",
        kind: SettingsValueKind::Int,
        default: SettingsValue::Int(100),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "UiNavigationKeyBindEnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(true),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "PerformanceStatsVisible",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "OnScreenProfilerEnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "MicroProfilerWebServerEnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "ChatVisible",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(true),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "ChatTranslationEnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "ChatTranslationFTUXShown",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(true),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "ChatTranslationToggleEnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "ChatTranslationLocale",
        kind: SettingsValueKind::String,
        default: SettingsValue::String(Cow::Borrowed("en_us")),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "PlayerListVisible",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "PlayerNamesEnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(true),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "BadgeVisible",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(true),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "AllTutorialsDisabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "CompletedTutorials",
        kind: SettingsValueKind::String,
        default: SettingsValue::String(Cow::Borrowed("")),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "OnboardingsCompleted",
        kind: SettingsValueKind::String,
        default: SettingsValue::String(Cow::Borrowed("")),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "DefaultCameraID",
        kind: SettingsValueKind::String,
        default: SettingsValue::String(Cow::Borrowed("")),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "gaID",
        kind: SettingsValueKind::String,
        default: SettingsValue::String(Cow::Borrowed("")),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "UsedCoreGuiIsVisibleToggle",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "UsedCustomGuiIsVisibleToggle",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "UsedHideHudShortcut",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "ReadAloud",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "VREnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "HasEverUsedVR",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "VignetteEnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(true),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "VignetteEnabledCustomOption",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(true),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "VRSmoothRotationEnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "VRSmoothRotationEnabledCustomOption",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(false),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "VRThirdPersonFollowCamEnabled",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(true),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "VRThirdPersonFollowCamEnabledCustomOption",
        kind: SettingsValueKind::Bool,
        default: SettingsValue::Bool(true),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "VRRotationIntensity",
        kind: SettingsValueKind::Int,
        default: SettingsValue::Int(1),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "VRComfortSetting",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(1),
        serialized: true,
        enum_name: Some("VRComfortSetting"),
    },
    SettingsProperty {
        name: "VRSafetyBubbleMode",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(0),
        serialized: true,
        enum_name: Some("VRSafetyBubbleMode"),
    },
    SettingsProperty {
        name: "PeoplePageLayout",
        kind: SettingsValueKind::Token,
        default: SettingsValue::Token(0),
        serialized: true,
        enum_name: Some("PeoplePageLayout"),
    },
    SettingsProperty {
        name: "PlayerHeight",
        kind: SettingsValueKind::Float,
        default: SettingsValue::Float(5.0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "MasterVolumeStudio",
        kind: SettingsValueKind::Float,
        default: SettingsValue::Float(1.0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "RCCProfilerRecordFrameRate",
        kind: SettingsValueKind::Int,
        default: SettingsValue::Int(0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "RCCProfilerRecordTimeFrame",
        kind: SettingsValueKind::Int,
        default: SettingsValue::Int(0),
        serialized: true,
        enum_name: None,
    },
    SettingsProperty {
        name: "MicroProfilerWebServerIP",
        kind: SettingsValueKind::String,
        default: SettingsValue::String(Cow::Borrowed("")),
        serialized: false,
        enum_name: None,
    },
    SettingsProperty {
        name: "MicroProfilerWebServerPort",
        kind: SettingsValueKind::Int,
        default: SettingsValue::Int(0),
        serialized: false,
        enum_name: None,
    },
];

/// Looks up a known property by name.
pub fn property(name: &str) -> Option<&'static SettingsProperty> {
    PROPERTIES.iter().find(|property| property.name == name)
}

/// One change a session made to the stored values.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsChange {
    /// The property name (`Rendering.QualityLevel` for the render setting).
    pub name: String,
    /// The value after the change.
    pub value: SettingsValue,
}

/// A failed settings read or write.
#[derive(Debug)]
pub enum SettingsError {
    /// A file operation failed.
    Io {
        /// The path involved.
        path: PathBuf,
        /// The operating-system reason.
        message: String,
    },
    /// The requested property is not part of the schema.
    UnknownProperty(String),
    /// A value has the wrong kind for the property.
    WrongKind {
        /// The property name.
        name: String,
        /// The expected kind.
        expected: SettingsValueKind,
        /// The supplied kind.
        found: SettingsValueKind,
    },
}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, message } => {
                write!(formatter, "settings file {}: {message}", path.display())
            }
            Self::UnknownProperty(name) => write!(formatter, "unknown setting {name}"),
            Self::WrongKind {
                name,
                expected,
                found,
            } => write!(
                formatter,
                "setting {name} expects {expected:?}, found {found:?}"
            ),
        }
    }
}

impl std::error::Error for SettingsError {}

/// A loaded settings document and the warnings produced while reading it.
#[derive(Debug)]
pub struct SettingsLoad {
    /// The store, with defaults filled for every property the file omitted.
    pub store: SettingsStore,
    /// Recoverable problems in the document, in document order.
    pub warnings: Vec<String>,
}

/// The mutable settings a client session shares with its engine.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: Option<PathBuf>,
    values: std::collections::BTreeMap<String, SettingsValue>,
    /// The render quality the renderer should use, `0` for automatic.
    rendering_quality: i64,
    /// Ordered property changes not yet delivered to scripts.
    pending: Vec<SettingsChange>,
    /// The last write failure, kept so the host can report it without
    /// aborting the session.
    last_error: Option<String>,
}

impl Default for SettingsStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsStore {
    /// Creates an in-memory store holding the documented defaults.
    pub fn new() -> Self {
        let mut values = std::collections::BTreeMap::new();
        for property in PROPERTIES {
            values.insert(property.name.to_owned(), property.default.clone());
        }
        Self {
            path: None,
            values,
            rendering_quality: 0,
            pending: Vec::new(),
            last_error: None,
        }
    }

    /// Loads `path`, falling back to the defaults when it is absent.
    ///
    /// A missing file is not an error: it is a first launch. A file that
    /// cannot be parsed yields defaults plus one warning, so a broken document
    /// never prevents the client from starting.
    pub fn load(path: impl Into<PathBuf>) -> SettingsLoad {
        let path = path.into();
        match fs::read(&path) {
            Ok(bytes) => parse_document(&path, &bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => SettingsLoad {
                store: Self::new().with_path(path),
                warnings: Vec::new(),
            },
            Err(error) => {
                let mut store = Self::new().with_path(path.clone());
                let message = format!("cannot read settings file {}: {error}", path.display());
                store.last_error = Some(message.clone());
                SettingsLoad {
                    store,
                    warnings: vec![message],
                }
            }
        }
    }

    /// The path this store persists to, when it has one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Attaches a persistence path without reading or writing it.
    pub fn with_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.path = Some(path.into());
        self.refresh_rendering_quality();
        self
    }

    /// The last write or read failure, when there was one.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Every known property value, in property order.
    pub fn properties(&self) -> impl Iterator<Item = (&'static SettingsProperty, &SettingsValue)> {
        PROPERTIES.iter().filter_map(|property| {
            self.values
                .get(property.name)
                .map(|value| (property, value))
        })
    }

    /// The value of `name`, when the store holds one.
    pub fn get(&self, name: &str) -> Option<&SettingsValue> {
        self.values.get(name)
    }

    /// The boolean value of `name`.
    pub fn get_bool(&self, name: &str) -> Option<bool> {
        self.get(name).and_then(SettingsValue::as_bool)
    }

    /// The integer value of `name`.
    pub fn get_int(&self, name: &str) -> Option<i64> {
        self.get(name).and_then(SettingsValue::as_int)
    }

    /// The numeric value of `name`.
    pub fn get_float(&self, name: &str) -> Option<f32> {
        self.get(name).and_then(SettingsValue::as_float)
    }

    /// The vector value of `name`.
    pub fn get_vector2(&self, name: &str) -> Option<[f32; 2]> {
        self.get(name).and_then(SettingsValue::as_vector2)
    }

    /// The string value of `name`.
    pub fn get_string(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(SettingsValue::as_str)
    }

    /// The render quality the renderer should use: `0` means automatic,
    /// otherwise `1..=21`.
    pub const fn rendering_quality(&self) -> i64 {
        self.rendering_quality
    }

    /// Writes a known property.
    ///
    /// A successful write updates the in-memory value and appends one change.
    /// When the store has a persistence path the document is rewritten
    /// immediately; a write failure is recorded in [`Self::last_error`] and
    /// does not roll the value back.
    pub fn set(&mut self, name: &str, value: SettingsValue) -> Result<(), SettingsError> {
        let Some(property) = property(name) else {
            return Err(SettingsError::UnknownProperty(name.to_owned()));
        };
        if property.kind != value.kind() {
            return Err(SettingsError::WrongKind {
                name: name.to_owned(),
                expected: property.kind,
                found: value.kind(),
            });
        }
        self.set_known(name, value);
        Ok(())
    }

    /// Writes a boolean property, returning the value actually stored.
    pub fn set_bool(&mut self, name: &str, value: bool) -> bool {
        let _ = self.set(name, SettingsValue::Bool(value));
        self.get_bool(name).unwrap_or(value)
    }

    /// Writes an integer property, returning the value actually stored.
    pub fn set_int(&mut self, name: &str, value: i64) -> i64 {
        let _ = self.set(name, SettingsValue::Int(value));
        self.get_int(name).unwrap_or(value)
    }

    /// Writes a float property, returning the value actually stored.
    pub fn set_float(&mut self, name: &str, value: f32) -> f32 {
        let _ = self.set(name, SettingsValue::Float(value));
        self.get_float(name).unwrap_or(value)
    }

    /// Writes a vector property, returning the value actually stored.
    pub fn set_vector2(&mut self, name: &str, value: [f32; 2]) -> [f32; 2] {
        let _ = self.set(name, SettingsValue::Vector2(value));
        self.get_vector2(name).unwrap_or(value)
    }

    /// Writes a render quality level, refreshing `GraphicsQualityLevel`.
    pub fn set_rendering_quality(&mut self, level: i64) {
        let level = level.clamp(0, 21);
        if level != self.rendering_quality {
            self.rendering_quality = level;
            if level > 0 {
                self.values
                    .insert("GraphicsQualityLevel".to_owned(), SettingsValue::Int(level));
            }
            self.pending.push(SettingsChange {
                name: "Rendering.QualityLevel".to_owned(),
                value: SettingsValue::Int(level),
            });
            self.save();
        }
    }

    /// Takes every change recorded since the previous call.
    pub fn take_changes(&mut self) -> Vec<SettingsChange> {
        std::mem::take(&mut self.pending)
    }

    /// Whether any change is waiting for a script.
    pub fn has_changes(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Tears down the store: flushes script-visible changes, writes the file
    /// and reports the final write error.
    pub fn save(&mut self) -> Option<&str> {
        self.path.as_ref()?;
        match self.write_file() {
            Ok(()) => {
                self.last_error = None;
                None
            }
            Err(error) => {
                self.last_error = Some(error.to_string());
                self.last_error.as_deref()
            }
        }
    }

    /// Writes the document to the attached path with an atomic rename.
    pub fn write_file(&self) -> Result<(), SettingsError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|error| SettingsError::Io {
                path: parent.to_path_buf(),
                message: error.to_string(),
            })?;
        }
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| SETTINGS_FILE_NAME.to_owned());
        let temporary = path.with_file_name(format!("{file_name}.tmp"));
        let document = self.to_xml();
        {
            let mut file = fs::File::create(&temporary).map_err(|error| SettingsError::Io {
                path: temporary.clone(),
                message: error.to_string(),
            })?;
            file.write_all(document.as_bytes())
                .map_err(|error| SettingsError::Io {
                    path: temporary.clone(),
                    message: error.to_string(),
                })?;
            file.flush().map_err(|error| SettingsError::Io {
                path: temporary.clone(),
                message: error.to_string(),
            })?;
        }
        fs::rename(&temporary, path).map_err(|error| SettingsError::Io {
            path: path.clone(),
            message: error.to_string(),
        })
    }

    /// Renders the `GlobalBasicSettings_13.xml` document.
    pub fn to_xml(&self) -> String {
        let mut out = String::new();
        out.push_str(
            "<roblox xmlns:xmime=\"http://www.w3.org/2005/05/xmlmime\" \
             xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
             xsi:noNamespaceSchemaLocation=\"http://www.roblox.com/roblox.xsd\" version=\"4\">\n",
        );
        out.push_str("\t<External>null</External>\n\t<External>nil</External>\n");
        out.push_str(&format!(
            "\t<Item class=\"UserGameSettings\" referent=\"{SETTINGS_REFERENT}\">\n\t\t<Properties>\n"
        ));
        for (name, value) in &self.values {
            let Some(property) = property(name) else {
                // Unknown values loaded from a newer document are preserved.
                write_value(&mut out, name, value, 3);
                continue;
            };
            if property.serialized {
                write_value(&mut out, name, value, 3);
            }
        }
        out.push_str("\t\t\t<BinaryString name=\"AttributesSerialize\"></BinaryString>\n");
        out.push_str(
            "\t\t\t<SecurityCapabilities name=\"Capabilities\">0</SecurityCapabilities>\n",
        );
        out.push_str("\t\t\t<bool name=\"DefinesCapabilities\">false</bool>\n");
        out.push_str("\t\t\t<string name=\"Name\">GameSettings</string>\n");
        out.push_str("\t\t\t<BinaryString name=\"SerializedOverrides\"></BinaryString>\n");
        out.push_str("\t\t\t<int64 name=\"SourceAssetId\">-1</int64>\n");
        out.push_str("\t\t</Properties>\n\t</Item>\n</roblox>\n");
        out
    }

    fn set_known(&mut self, name: &str, value: SettingsValue) {
        let value = self.normalize(name, value);
        let changed = self.values.get(name) != Some(&value);
        if !changed {
            return;
        }
        self.values.insert(name.to_owned(), value.clone());
        self.pending.push(SettingsChange {
            name: name.to_owned(),
            value: value.clone(),
        });
        match name {
            "MouseSensitivity" => {
                let x = value.as_float().unwrap_or(1.0);
                self.update_derived(
                    "MouseSensitivityFirstPerson",
                    SettingsValue::Vector2([x, x]),
                );
                self.update_derived(
                    "MouseSensitivityThirdPerson",
                    SettingsValue::Vector2([x, x]),
                );
            }
            "MouseSensitivityFirstPerson" | "MouseSensitivityThirdPerson" => {
                if let Some([x, _]) = value.as_vector2() {
                    self.update_derived("MouseSensitivity", SettingsValue::Float(x));
                }
            }
            "ComputerCameraMovementMode" => {
                self.update_derived("ComputerCameraMovementChanged", SettingsValue::Bool(true));
            }
            "ComputerMovementMode" => {
                self.update_derived("ComputerMovementChanged", SettingsValue::Bool(true));
            }
            "TouchCameraMovementMode" => {
                self.update_derived("TouchCameraMovementChanged", SettingsValue::Bool(true));
            }
            "TouchMovementMode" => {
                self.update_derived("TouchMovementChanged", SettingsValue::Bool(true));
            }
            "SavedQualityLevel" => {
                if let Some(saved) = value.as_int() {
                    self.rendering_quality = map_saved_quality(saved);
                    if self.rendering_quality > 0 {
                        self.values.insert(
                            "GraphicsQualityLevel".to_owned(),
                            SettingsValue::Int(self.rendering_quality),
                        );
                    }
                    self.pending.push(SettingsChange {
                        name: "Rendering.QualityLevel".to_owned(),
                        value: SettingsValue::Int(self.rendering_quality),
                    });
                }
            }
            "GraphicsQualityLevel" => {
                if let Some(level) = value.as_int() {
                    self.rendering_quality = if saved_quality_is_automatic(self) {
                        0
                    } else {
                        level.clamp(0, 21)
                    };
                }
            }
            _ => {}
        }
        self.save();
    }

    /// Updates a value that follows a property write without appending a
    /// second change for the derived property.
    fn update_derived(&mut self, name: &str, value: SettingsValue) {
        if self.values.get(name) == Some(&value) {
            return;
        }
        self.values.insert(name.to_owned(), value);
    }

    fn normalize(&self, name: &str, value: SettingsValue) -> SettingsValue {
        match (name, value) {
            (
                "MasterVolume" | "MasterVolumeStudio" | "PreferredTransparency",
                SettingsValue::Float(v),
            ) => SettingsValue::Float(v.clamp(0.0, 1.0)),
            ("GamepadCameraSensitivity" | "MouseSensitivity", SettingsValue::Float(v)) => {
                SettingsValue::Float(if v.is_finite() { v.max(0.0) } else { 1.0 })
            }
            ("GraphicsQualityLevel", SettingsValue::Int(v)) => SettingsValue::Int(v.clamp(0, 21)),
            ("SavedQualityLevel", SettingsValue::Token(v)) => SettingsValue::Token(v.min(10)),
            ("UIScaleMultiplierHundredths", SettingsValue::Int(v)) => {
                SettingsValue::Int(v.clamp(0, 200))
            }
            (_, SettingsValue::Vector2([x, y])) => SettingsValue::Vector2([
                if x.is_finite() { x.max(0.0) } else { 1.0 },
                if y.is_finite() { y.max(0.0) } else { 1.0 },
            ]),
            (_, value) => value,
        }
    }

    fn refresh_rendering_quality(&mut self) {
        let saved = self.get_int("SavedQualityLevel").unwrap_or(0).clamp(0, 10);
        let stored = self.get_int("GraphicsQualityLevel").unwrap_or(0);
        self.rendering_quality = if saved == 0 {
            0
        } else if stored > 0 {
            stored.clamp(1, 21)
        } else {
            map_saved_quality(saved)
        };
    }
}

/// Maps a `SavedQualitySetting` value to the render quality the menu uses.
fn map_saved_quality(saved: i64) -> i64 {
    if saved <= 0 {
        return 0;
    }
    // Levels 1..10 map onto the settings page's integer slider: level 1 is
    // quality 1, level 10 is quality 21, and 20 snaps to 21.
    let saved = saved.clamp(1, 10);
    if saved == 1 {
        return 1;
    }
    let level = (21 * saved / 10).clamp(1, 21);
    if level == 20 { 21 } else { level }
}

fn saved_quality_is_automatic(store: &SettingsStore) -> bool {
    store.get_int("SavedQualityLevel").unwrap_or(0) == 0
}

/// Parses one document.
fn parse_document(path: &Path, bytes: &[u8]) -> SettingsLoad {
    let mut store = SettingsStore::new().with_path(path.to_path_buf());
    let mut warnings = Vec::new();
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text.strip_prefix('\u{feff}').unwrap_or(text),
        Err(error) => {
            let message = format!("settings file {} is not UTF-8: {error}", path.display());
            store.last_error = Some(message.clone());
            return SettingsLoad {
                store,
                warnings: vec![message],
            };
        }
    };
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(true);
    let mut in_item = false;
    let mut in_properties = false;
    let mut completed = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                let name = local_name(&event);
                if name == "Item" {
                    if attribute(&event, "class").as_deref() == Some("UserGameSettings") {
                        in_item = true;
                    }
                } else if in_item && name == "Properties" {
                    in_properties = true;
                } else if in_properties {
                    match parse_value(&mut reader, &event, &mut warnings) {
                        Some((property, value)) => {
                            store.set_loaded(property, value);
                        }
                        None => skip_element(&mut reader, &event),
                    }
                }
            }
            Ok(Event::Empty(_)) if in_properties => {}
            Ok(Event::End(event)) => {
                let name = end_name(&event);
                if name == "Properties" {
                    in_properties = false;
                } else if name == "Item" {
                    in_item = false;
                } else if name == "roblox" {
                    completed = true;
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => {
                let message = format!(
                    "settings file {} is not valid XML near byte {}: {error}",
                    path.display(),
                    reader.buffer_position()
                );
                store.last_error = Some(message.clone());
                warnings.push(message);
                break;
            }
        }
    }
    if !completed && !text.trim().is_empty() {
        let message = format!(
            "settings file {} is incomplete (missing </roblox>)",
            path.display()
        );
        store.last_error = Some(message.clone());
        warnings.push(message);
    }
    store.refresh_rendering_quality();
    SettingsLoad { store, warnings }
}

impl SettingsStore {
    /// Applies a value read from a document without recording a change.
    fn set_loaded(&mut self, name: String, value: SettingsValue) {
        // Instance metadata is regenerated by the writer; keeping the loaded
        // copy would duplicate it on the next save.
        if matches!(
            name.as_str(),
            "Name"
                | "AttributesSerialize"
                | "Capabilities"
                | "DefinesCapabilities"
                | "SerializedOverrides"
                | "SourceAssetId"
                | "Tags"
        ) {
            return;
        }
        self.values.insert(name, value);
    }
}

/// Parses one `<Properties>` child, leaving the reader after its end tag.
fn parse_value(
    reader: &mut Reader<&[u8]>,
    start: &BytesStart<'_>,
    warnings: &mut Vec<String>,
) -> Option<(String, SettingsValue)> {
    let property = attribute(start, "name")?;
    let element = local_name(start);
    let value = match element.as_str() {
        "bool" => SettingsValue::Bool(read_text(reader).trim() == "true"),
        "int" | "int64" => read_text(reader)
            .trim()
            .parse()
            .ok()
            .map(SettingsValue::Int)?,
        "float" | "double" => read_text(reader)
            .trim()
            .parse()
            .ok()
            .map(SettingsValue::Float)?,
        "token" => read_text(reader)
            .trim()
            .parse()
            .ok()
            .map(SettingsValue::Token)?,
        "string" => SettingsValue::String(Cow::Owned(read_text(reader))),
        "Vector2" => {
            let mut x = 0.0;
            let mut y = 0.0;
            loop {
                match reader.read_event() {
                    Ok(Event::Start(child)) => {
                        let name = local_name(&child);
                        if name == "X" || name == "Y" {
                            let text = read_text(reader);
                            let parsed: f32 = match text.trim().parse() {
                                Ok(value) => value,
                                Err(_) => {
                                    warnings.push(format!(
                                        "setting {property}: cannot parse {name} value {text:?}"
                                    ));
                                    0.0
                                }
                            };
                            if name == "X" {
                                x = parsed;
                            } else {
                                y = parsed;
                            }
                        } else {
                            skip_element(reader, &child);
                        }
                    }
                    Ok(Event::End(child)) => {
                        if end_name(&child) == "Vector2" {
                            break;
                        }
                    }
                    Ok(Event::Eof) => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            SettingsValue::Vector2([x, y])
        }
        _ => {
            // The typed value is one we do not model; consume it whole.
            skip_element(reader, start);
            return None;
        }
    };
    Some((property, value))
}

fn read_text(reader: &mut Reader<&[u8]>) -> String {
    let mut text = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Text(value)) => {
                text.push_str(&value.xml10_content());
            }
            Ok(Event::CData(value)) => {
                text.push_str(value.as_ref());
            }
            Ok(Event::End(_)) | Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {}
        }
    }
    text
}

fn skip_element(reader: &mut Reader<&[u8]>, _start: &BytesStart<'_>) {
    let mut depth = 1usize;
    while depth > 0 {
        match reader.read_event() {
            Ok(Event::Start(_)) => depth += 1,
            Ok(Event::End(_)) => depth -= 1,
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

fn local_name(event: &BytesStart<'_>) -> String {
    event.name().local_name().as_ref().to_owned()
}

fn end_name(event: &quick_xml::events::BytesEnd<'_>) -> String {
    event.name().local_name().as_ref().to_owned()
}

fn attribute(event: &BytesStart<'_>, name: &str) -> Option<String> {
    for attribute in event.attributes().flatten() {
        if attribute.key.local_name().as_ref() == name {
            return attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|value| value.into_owned());
        }
    }
    None
}

fn write_value(out: &mut String, name: &str, value: &SettingsValue, indent: usize) {
    let padding = "\t".repeat(indent);
    match value {
        SettingsValue::Bool(value) => {
            out.push_str(&format!(
                "{padding}<bool name=\"{}\">{value}</bool>\n",
                escape(name)
            ));
        }
        SettingsValue::Int(value) => {
            out.push_str(&format!(
                "{padding}<int name=\"{}\">{value}</int>\n",
                escape(name)
            ));
        }
        SettingsValue::Float(value) => {
            out.push_str(&format!(
                "{padding}<float name=\"{}\">{value}</float>\n",
                escape(name)
            ));
        }
        SettingsValue::Token(value) => {
            out.push_str(&format!(
                "{padding}<token name=\"{}\">{value}</token>\n",
                escape(name)
            ));
        }
        SettingsValue::Vector2([x, y]) => {
            out.push_str(&format!(
                "{padding}<Vector2 name=\"{}\">\n{padding}\t<X>{x}</X>\n{padding}\t<Y>{y}</Y>\n{padding}</Vector2>\n",
                escape(name)
            ));
        }
        SettingsValue::String(value) => {
            out.push_str(&format!(
                "{padding}<string name=\"{}\">{}</string>\n",
                escape(name),
                escape(value)
            ));
        }
    }
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_follow_the_documented_profile() {
        let store = SettingsStore::new();
        assert_eq!(store.get_float("MasterVolume"), Some(0.5));
        assert_eq!(store.get_float("MouseSensitivity"), Some(1.0));
        assert_eq!(store.get_int("SavedQualityLevel"), Some(0));
        assert_eq!(store.get_int("ControlMode"), Some(1));
        assert_eq!(store.get_bool("ChatVisible"), Some(true));
        assert_eq!(store.get_bool("PlayerListVisible"), Some(false));
        assert_eq!(store.get_int("PreferredTextSize"), Some(1));
        assert_eq!(store.get_float("PreferredTransparency"), Some(1.0));
        assert_eq!(store.get_bool("ReducedMotion"), Some(false));
        assert_eq!(store.get_int("Rendering.QualityLevel"), None);
        assert_eq!(store.rendering_quality(), 0);
    }

    #[test]
    fn writing_a_property_records_one_change_and_derives_mouse_aliases() {
        let mut store = SettingsStore::new();
        store.set_float("MouseSensitivity", 0.3);
        assert_eq!(
            store.get_vector2("MouseSensitivityFirstPerson"),
            Some([0.3, 0.3])
        );
        assert_eq!(
            store.get_vector2("MouseSensitivityThirdPerson"),
            Some([0.3, 0.3])
        );
        let changes = store.take_changes();
        assert_eq!(
            changes,
            vec![SettingsChange {
                name: "MouseSensitivity".to_owned(),
                value: SettingsValue::Float(0.3),
            }]
        );

        store.set_vector2("MouseSensitivityThirdPerson", [0.7, 0.7]);
        assert_eq!(store.get_float("MouseSensitivity"), Some(0.7));
        assert!(store.has_changes());
    }

    #[test]
    fn saved_quality_updates_the_render_level() {
        let mut store = SettingsStore::new();
        store
            .set("SavedQualityLevel", SettingsValue::Token(10))
            .unwrap();
        assert_eq!(store.rendering_quality(), 21);
        assert_eq!(store.get_int("GraphicsQualityLevel"), Some(21));
        let changes = store.take_changes();
        assert_eq!(changes[0].name, "SavedQualityLevel");
        assert_eq!(changes[1].name, "Rendering.QualityLevel");
        store.set_rendering_quality(5);
        assert_eq!(store.rendering_quality(), 5);
        assert_eq!(
            store.take_changes().last().unwrap().name,
            "Rendering.QualityLevel"
        );
    }

    #[test]
    fn the_document_round_trips_through_a_file() {
        let directory =
            std::env::temp_dir().join(format!("rustblox-settings-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(SETTINGS_FILE_NAME);
        {
            let mut store = SettingsStore::new().with_path(path.clone());
            store.set_float("MasterVolume", 0.1);
            store
                .set("SavedQualityLevel", SettingsValue::Token(10))
                .unwrap();
            store.set_vector2("MouseSensitivityFirstPerson", [0.3, 0.3]);
            store.write_file().unwrap();
        }
        let loaded = SettingsStore::load(&path);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.store.get_float("MasterVolume"), Some(0.1f32));
        assert_eq!(loaded.store.get_int("SavedQualityLevel"), Some(10));
        assert_eq!(
            loaded.store.get_vector2("MouseSensitivityFirstPerson"),
            Some([0.3, 0.3])
        );
        assert_eq!(loaded.store.rendering_quality(), 21);
        let document = loaded.store.to_xml();
        assert!(document.contains("<string name=\"Name\">GameSettings</string>"));
        assert_eq!(document.matches("name=\"Name\"").count(), 1);
        assert!(document.contains("<float name=\"MasterVolume\">0.1</float>"));
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_malformed_document_falls_back_to_defaults() {
        let directory =
            std::env::temp_dir().join(format!("rustblox-settings-bad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(SETTINGS_FILE_NAME);
        fs::write(&path, b"<roblox><Item class=\"UserGameSettings\">").unwrap();
        let loaded = SettingsStore::load(&path);
        assert!(!loaded.warnings.is_empty());
        assert_eq!(loaded.store.get_float("MasterVolume"), Some(0.5));
        fs::remove_dir_all(&directory).unwrap();
    }
}
