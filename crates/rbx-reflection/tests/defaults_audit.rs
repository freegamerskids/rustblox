//! Default-kind audit for the rendering, GUI, lighting, light, sound,
//! physics, Humanoid, Camera, Players and StarterPlayer areas.
//!
//! The count covers properties declared on a class inside those areas, not
//! the same inherited `Instance` boilerplate counted once per concrete class.
//! It ignores read-only, hidden, not-scriptable, write-only and deprecated
//! declarations because those are computed or internal values rather than
//! constructor defaults. A remaining zero fallback is a property whose value
//! the engine materialises from its type's zero despite no dump or curated
//! default; the list is printed when the recorded number changes.
//!
//! The enum audit records the same kind of gap for enum-typed properties:
//! they have no implicit zero, so a declaration with neither a dump nor a
//! curated default resolves to `None`.

use rbx_reflection::{DefaultKind, PropertyTag, PropertyValueType, database};
use rbx_variant::{Color3, EnumValue, UDim2, Variant, VariantType, Vector3};

/// Classes whose instances are mapped by the scene, GUI or physics layers.
const AREA_ROOTS: &[&str] = &[
    "BasePart",
    "GuiBase2d",
    "UIBase",
    "Light",
    "PostEffect",
    "SoundEffect",
    "JointInstance",
    "Constraint",
    "Humanoid",
    "Animator",
    "Animation",
    "HumanoidDescription",
    "Camera",
];

/// Area classes that do not descend from one of [`AREA_ROOTS`].
const AREA_CLASSES: &[&str] = &[
    "Lighting",
    "Atmosphere",
    "Sky",
    "Decal",
    "Texture",
    "Highlight",
    "Beam",
    "Trail",
    "ParticleEmitter",
    "ParticleEmitter2D",
    "Sound",
    "SoundGroup",
    "SoundService",
    "Workspace",
    "Players",
    "StarterPlayer",
];

/// Recorded number of remaining script-visible zero fallbacks in the areas.
const EXPECTED_ZERO_FALLBACKS: usize = 115;

/// Recorded number of script-visible enum declarations with no explicit
/// default after the enum-default curation pass.
const EXPECTED_ENUM_WITHOUT_DEFAULT: usize = 84;

fn in_area(class: &str) -> bool {
    AREA_CLASSES.contains(&class) || AREA_ROOTS.iter().any(|root| database().is_a(class, root))
}

fn excluded(tag: PropertyTag) -> bool {
    matches!(
        tag,
        PropertyTag::Hidden
            | PropertyTag::NotScriptable
            | PropertyTag::ReadOnly
            | PropertyTag::WriteOnly
            | PropertyTag::Deprecated
    )
}

#[test]
fn area_defaults_are_curated_or_recorded() {
    let database = database();
    let mut remaining = Vec::new();
    for class in database.classes() {
        if !in_area(&class.name) {
            continue;
        }
        for property in &class.properties {
            if property.tags.iter().copied().any(excluded) {
                continue;
            }
            if database.default_kind(&class.name, &property.name) == Some(DefaultKind::ZeroFallback)
            {
                remaining.push(format!("{}.{}", class.name, property.name));
            }
        }
    }
    eprintln!("area zero-fallback defaults: {}", remaining.len());
    for name in &remaining {
        eprintln!("  {name}");
    }
    assert_eq!(
        remaining.len(),
        EXPECTED_ZERO_FALLBACKS,
        "remaining area zero fallbacks changed:\n{}",
        remaining.join("\n")
    );
}

#[test]
fn script_visible_enum_defaults_are_curated_or_recorded() {
    let database = database();
    let mut remaining = Vec::new();
    for class in database.classes() {
        for property in &class.properties {
            if property.tags.iter().copied().any(excluded) {
                continue;
            }
            if !matches!(
                &property.value_type,
                PropertyValueType::Variant(VariantType::Enum)
            ) {
                continue;
            }
            if database.default_kind(&class.name, &property.name).is_none() {
                remaining.push(format!("{}.{}", class.name, property.name));
            }
        }
    }
    eprintln!(
        "script-visible enum declarations without a default: {}",
        remaining.len()
    );
    for name in &remaining {
        eprintln!("  {name}");
    }
    assert_eq!(
        remaining.len(),
        EXPECTED_ENUM_WITHOUT_DEFAULT,
        "remaining enum declarations without a default changed:\n{}",
        remaining.join("\n")
    );
}

#[test]
fn curated_enum_defaults_resolve() {
    let database = database();
    let cases = [
        ("GuiBase2d", "SelectionBehaviorUp", "SelectionBehavior", 0),
        ("GuiBase2d", "SelectionBehaviorDown", "SelectionBehavior", 0),
        ("GuiBase2d", "SelectionBehaviorLeft", "SelectionBehavior", 0),
        (
            "GuiBase2d",
            "SelectionBehaviorRight",
            "SelectionBehavior",
            0,
        ),
        ("BasePart", "BackSurface", "SurfaceType", 0),
        ("BasePart", "BottomSurface", "SurfaceType", 0),
        ("BasePart", "FrontSurface", "SurfaceType", 0),
        ("BasePart", "LeftSurface", "SurfaceType", 0),
        ("BasePart", "RightSurface", "SurfaceType", 0),
        ("BasePart", "TopSurface", "SurfaceType", 0),
        ("SpotLight", "Face", "NormalId", 5),
        ("SurfaceLight", "Face", "NormalId", 5),
        ("SurfaceGuiBase", "Face", "NormalId", 5),
        ("GuiObject", "AutomaticSize", "AutomaticSize", 0),
        ("BaseScript", "RunContext", "RunContext", 0),
        ("Player", "CameraMode", "CameraMode", 0),
        (
            "Player",
            "DevCameraOcclusionMode",
            "DevCameraOcclusionMode",
            0,
        ),
        ("StarterGui", "ScreenOrientation", "ScreenOrientation", 4),
        (
            "DraggerService",
            "DraggerCoordinateSpace",
            "DraggerCoordinateSpace",
            0,
        ),
        (
            "DraggerService",
            "DraggerMovementMode",
            "DraggerMovementMode",
            0,
        ),
        (
            "RenderSettings",
            "FrameRateManager",
            "FramerateManagerMode",
            0,
        ),
        ("RenderSettings", "GraphicsMode", "GraphicsMode", 1),
        (
            "RenderSettings",
            "MeshPartDetailLevel",
            "MeshPartDetailLevel",
            0,
        ),
        ("RunService", "RunState", "RunState", 0),
        ("FaceInstance", "Face", "NormalId", 5),
        ("TriangleMeshPart", "FluidFidelity", "FluidFidelity", 0),
        ("RenderSettings", "ViewMode", "ViewMode", 0),
    ];
    for (class, property, enum_name, value) in cases {
        assert_eq!(
            database.default_kind(class, property),
            Some(DefaultKind::Curated),
            "{class}.{property}"
        );
        assert_eq!(
            database.default_value(class, property),
            Some(Variant::Enum(EnumValue(value))),
            "{class}.{property}"
        );
        assert_eq!(
            database
                .property(class, property)
                .and_then(|property| property.enum_name.as_deref()),
            Some(enum_name),
            "{class}.{property}"
        );
    }
    // GuiObject inherits the selection defaults from GuiBase2d.
    assert_eq!(
        database.default_value("TextButton", "SelectionBehaviorUp"),
        Some(Variant::Enum(EnumValue(0)))
    );
}

#[test]
fn default_kinds_are_visible() {
    assert_eq!(
        database().default_kind("Part", "Shape"),
        Some(DefaultKind::Dump)
    );
    assert_eq!(
        database().default_kind("BasePart", "CanCollide"),
        Some(DefaultKind::Curated)
    );
    assert_eq!(
        database().default_kind("Part", "Name"),
        Some(DefaultKind::Name)
    );
    assert_eq!(
        database().default_kind("BasePart", "CFrame"),
        Some(DefaultKind::ZeroFallback)
    );
    assert_eq!(database().default_kind("Tween", "TweenInfo"), None);
    assert_eq!(database().default_kind("Part", "NoSuchProperty"), None);
}

#[test]
fn curated_area_values_resolve() {
    let database = database();
    assert_eq!(
        database.default_value("ScreenGui", "Enabled"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("ScreenGui", "ResetOnSpawn"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("GuiObject", "Size"),
        Some(Variant::UDim2(UDim2::from_offset(100.0, 100.0)))
    );
    assert_eq!(
        database.default_value("GuiObject", "Interactable"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("GuiButton", "InputSink"),
        Some(Variant::Enum(rbx_variant::EnumValue(1)))
    );
    assert_eq!(
        database.default_value("Light", "Enabled"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("Light", "Brightness"),
        Some(Variant::Float32(1.0))
    );
    assert_eq!(
        database.default_value("Light", "Color"),
        Some(Variant::Color3(Color3::new(1.0, 1.0, 1.0)))
    );
    assert_eq!(
        database.default_value("PointLight", "Range"),
        Some(Variant::Float32(8.0))
    );
    assert_eq!(
        database.default_value("SpotLight", "Range"),
        Some(Variant::Float32(16.0))
    );
    assert_eq!(
        database.default_value("SpotLight", "Angle"),
        Some(Variant::Float32(90.0))
    );
    assert_eq!(
        database.default_value("Lighting", "Ambient"),
        Some(Variant::Color3(Color3::new(0.0, 0.0, 0.0)))
    );
    assert_eq!(
        database.default_value("Lighting", "GlobalShadows"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("Lighting", "ShadowSoftness"),
        Some(Variant::Float32(0.2))
    );
    assert_eq!(
        database.default_value("Workspace", "Gravity"),
        Some(Variant::Float32(196.2))
    );
    assert_eq!(
        database.default_value("Workspace", "FallenPartsDestroyHeight"),
        Some(Variant::Float32(-500.0))
    );
    assert_eq!(
        database.default_value("Workspace", "FallHeightEnabled"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("Workspace", "AirDensity"),
        Some(Variant::Float32(0.001225))
    );
    assert_eq!(
        database.default_value("Workspace", "GlobalWind"),
        Some(Variant::Vector3(Vector3::ZERO))
    );
    assert!(matches!(
        database.default_value("Beam", "Color"),
        Some(Variant::ColorSequence(_))
    ));
    assert_eq!(
        database.default_value("SoundEffect", "Enabled"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("Players", "CharacterAutoLoads"),
        Some(Variant::Bool(true))
    );
    assert_eq!(
        database.default_value("Players", "RespawnTime"),
        Some(Variant::Float32(5.0))
    );
    assert_eq!(
        database.default_value("Players", "MaxPlayers"),
        Some(Variant::Int32(12))
    );
    assert_eq!(
        database.default_value("Players", "UseStrafingAnimations"),
        Some(Variant::Bool(false))
    );
    assert_eq!(
        database.default_kind("Players", "CharacterAutoLoads"),
        Some(DefaultKind::Curated)
    );
    assert_eq!(
        database.default_kind("Players", "MaxPlayers"),
        Some(DefaultKind::Curated)
    );
    // The dump already publishes the StarterPlayer and Humanoid values the
    // character controller consumes, so they are not curated duplicates.
    assert_eq!(
        database.default_kind("StarterPlayer", "CharacterWalkSpeed"),
        Some(DefaultKind::Dump)
    );
    assert_eq!(
        database.default_value("StarterPlayer", "CharacterJumpPower"),
        Some(Variant::Float32(50.0))
    );
    assert_eq!(
        database.default_kind("Humanoid", "WalkSpeed"),
        Some(DefaultKind::Dump)
    );
    assert_eq!(
        database.default_value("Humanoid", "MaxHealth"),
        Some(Variant::Float32(100.0))
    );
    assert_eq!(
        database.default_value("Humanoid", "HipHeight"),
        Some(Variant::Float32(0.0))
    );
}
