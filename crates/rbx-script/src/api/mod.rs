//! Generic, reflection-driven member access.
//!
//! Every class member declared by the metadata database is reachable through
//! script syntax even when its engine behaviour is not implemented:
//!
//! - a readable property reads its stored value, the declaration's default,
//!   or a declared-type fallback;
//! - a writable property accepts a value of its declared type and lets the
//!   instance tree validate and coerce it;
//! - a function or callback resolves to a Luau function, and a function with
//!   no dedicated implementation raises `<Class>.<Name> is not implemented`
//!   when called;
//! - an event resolves to an `RBXScriptSignal`;
//! - a declared legacy spelling (`findFirstChild`, `children`, `archivable`)
//!   resolves to the canonical member it names, which owns the behaviour and
//!   the access rules.
//!
//! The module also owns the value bridge used by the ordinary property path,
//! so a declared type without a Luau representation reads as `nil` instead of
//! failing the access.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Lua, MultiValue, Value};
use rbx_variant::{
    Attributes, Axes, BrickColor, CFrame, Color3, Color3uint8, ColorSequence, Content, ContentId,
    EnumValue, Faces, Font, FontStyle, NumberRange, NumberSequence, ProtectedString, Ray, Rect,
    Region3, Region3int16, SecurityCapabilities, SharedString, Tags, UDim, UDim2, UniqueId,
    Variant, VariantType, Vector2, Vector2int16, Vector3, Vector3int16,
};

use crate::convert::{lua_to_variant, variant_to_lua};
use crate::enum_api;
use crate::error::ScriptError;
use crate::host::{self, HostState, flush};
use crate::metadata::{PropertySpec, ScriptMetadata};

/// The canonical member a declared legacy spelling names.
///
/// The pinned API dump declares deprecated lowercase spellings beside their
/// PascalCase members and a few documented legacy aliases; the metadata
/// precomputes which declared names fold to a canonical one, so this lookup
/// allocates nothing and an undeclared spelling keeps raising at the call
/// site. A name with no canonical sibling returns `None` and is used as
/// written.
pub(crate) fn canonical_member(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    name: &str,
) -> Option<&'static str> {
    let metadata = host.borrow().metadata.clone();
    metadata.canonical_member(class, name)
}

/// The script access rules of a reflected property.
pub(crate) fn property_access(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    name: &str,
) -> Option<PropertySpec> {
    let metadata = host.borrow().metadata.clone();
    metadata.property_spec(class, name)
}

/// Whether a variant type has a Luau representation.
///
/// A declared type without one (for example `UniqueId` or the asset blobs)
/// reads as `nil`. This keeps every reflected property readable without
/// inventing a value the Luau API does not define. `Attributes` and `Tags`
/// have a table representation and are bridged.
fn has_script_bridge(ty: VariantType) -> bool {
    matches!(
        ty,
        VariantType::Bool
            | VariantType::Int32
            | VariantType::Int64
            | VariantType::Float32
            | VariantType::Float64
            | VariantType::String
            | VariantType::BinaryString
            | VariantType::ProtectedString
            | VariantType::Content
            | VariantType::ContentId
            | VariantType::Axes
            | VariantType::Faces
            | VariantType::BrickColor
            | VariantType::CFrame
            | VariantType::OptionalCFrame
            | VariantType::Color3
            | VariantType::Color3uint8
            | VariantType::ColorSequence
            | VariantType::NumberSequence
            | VariantType::NumberRange
            | VariantType::Enum
            | VariantType::Font
            | VariantType::PhysicalProperties
            | VariantType::Ray
            | VariantType::Rect
            | VariantType::Ref
            | VariantType::Region3
            | VariantType::Region3int16
            | VariantType::SharedString
            | VariantType::UDim
            | VariantType::UDim2
            | VariantType::Vector2
            | VariantType::Vector2int16
            | VariantType::Vector3
            | VariantType::Vector3int16
            | VariantType::SecurityCapabilities
            | VariantType::Tags
            | VariantType::Attributes
    )
}

/// The Lua value of an enum item with numeric value `number`.
pub(crate) fn enum_value_for(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enum_name: &str,
    number: u32,
) -> mlua::Result<Value> {
    let items = host
        .borrow()
        .metadata
        .enum_items(enum_name)
        .unwrap_or_default();
    if let Some((name, _)) = items.iter().find(|(_, item)| *item == number) {
        let item = enum_api::item_value(lua, host, enum_name, name)?;
        return Ok(Value::UserData(item));
    }
    Ok(Value::Integer(i64::from(number)))
}

/// Converts a stored property value into the script-visible value.
///
/// Enum values are mapped through the property's declared enumeration, and a
/// type the Luau bridge does not define reads as `nil`.
pub(crate) fn property_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    class: &str,
    key: &str,
    value: &Variant,
) -> mlua::Result<Value> {
    if let Variant::Enum(EnumValue(number)) = value {
        let enum_name = host.borrow().metadata.property_enum(class, key);
        if let Some(enum_name) = enum_name {
            return enum_value_for(lua, host, &enum_name, *number);
        }
    }
    match value {
        Variant::Attributes(attributes) => {
            let table = lua.create_table()?;
            for (name, value) in attributes {
                table.raw_set(
                    name.as_str(),
                    variant_to_lua(lua, host, value).map_err(mlua::Error::from)?,
                )?;
            }
            return Ok(Value::Table(table));
        }
        Variant::Tags(tags) => {
            let table = lua.create_table()?;
            for (index, tag) in tags.0.iter().enumerate() {
                table.raw_set(index + 1, lua.create_string(tag)?)?;
            }
            return Ok(Value::Table(table));
        }
        _ => {}
    }
    if !has_script_bridge(value.ty()) || matches!(value, Variant::Content(Content::Object(_))) {
        return Ok(Value::Nil);
    }
    variant_to_lua(lua, host, value).map_err(mlua::Error::from)
}

/// Reads a reflected property that has no stored value.
///
/// Order: the declaration's default override, the enum's default item (or its
/// lowest item when no default is recorded), then the declared type's zero
/// value. A property whose declaration has no value type reads as `nil`.
pub(crate) fn default_property_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    class: &str,
    key: &str,
    spec: PropertySpec,
) -> Result<Value, ScriptError> {
    let metadata = host.borrow().metadata.clone();
    if let Some(value) = metadata.default_property(class, key) {
        return property_value(lua, host, class, key, &value).map_err(ScriptError::from);
    }
    let Some(value_type) = spec.value_type else {
        return Ok(Value::Nil);
    };
    if value_type == VariantType::Enum {
        if let Some(enum_name) = metadata.property_enum(class, key) {
            return default_enum_item(lua, host, &enum_name).map_err(ScriptError::from);
        }
        return Ok(Value::Nil);
    }
    let Some(zero) = zero_variant(value_type) else {
        return Ok(Value::Nil);
    };
    property_value(lua, host, class, key, &zero).map_err(ScriptError::from)
}

/// The default item of an enumeration: value zero when declared, otherwise
/// the lowest declared value.
fn default_enum_item(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enum_name: &str,
) -> mlua::Result<Value> {
    let items = host
        .borrow()
        .metadata
        .enum_items(enum_name)
        .unwrap_or_default();
    let item = items
        .iter()
        .find(|(_, value)| *value == 0)
        .or_else(|| items.iter().min_by_key(|(_, value)| *value));
    match item {
        Some((name, _)) => {
            let value = enum_api::item_value(lua, host, enum_name, name)?;
            Ok(Value::UserData(value))
        }
        None => Ok(Value::Nil),
    }
}

/// A zero value for a declared property type, when the type defines one.
fn zero_variant(ty: VariantType) -> Option<Variant> {
    Some(match ty {
        VariantType::Bool => Variant::Bool(false),
        VariantType::Int32 => Variant::Int32(0),
        VariantType::Int64 => Variant::Int64(0),
        VariantType::Float32 => Variant::Float32(0.0),
        VariantType::Float64 => Variant::Float64(0.0),
        VariantType::String => Variant::String(String::new()),
        VariantType::BinaryString => Variant::BinaryString(Vec::new()),
        VariantType::ProtectedString => Variant::ProtectedString(ProtectedString(String::new())),
        VariantType::Content => Variant::Content(Content::None),
        VariantType::ContentId => Variant::ContentId(ContentId(String::new())),
        VariantType::Axes => Variant::Axes(Axes::default()),
        VariantType::Faces => Variant::Faces(Faces::default()),
        VariantType::BrickColor => Variant::BrickColor(BrickColor::DEFAULT),
        VariantType::CFrame => Variant::CFrame(CFrame::IDENTITY),
        VariantType::OptionalCFrame => Variant::OptionalCFrame(None),
        VariantType::Color3 => Variant::Color3(Color3::new(0.0, 0.0, 0.0)),
        VariantType::Color3uint8 => Variant::Color3uint8(Color3uint8::default()),
        VariantType::ColorSequence => {
            Variant::ColorSequence(ColorSequence::constant(Color3::new(0.0, 0.0, 0.0)).ok()?)
        }
        VariantType::NumberSequence => Variant::NumberSequence(NumberSequence::constant(0.0)),
        VariantType::NumberRange => Variant::NumberRange(NumberRange::new(0.0)),
        VariantType::Font => Variant::Font(Font::default()),
        VariantType::PhysicalProperties => Variant::PhysicalProperties(None),
        VariantType::Ray => Variant::Ray(Ray::default()),
        VariantType::Rect => Variant::Rect(Rect::from_corners(0.0, 0.0, 0.0, 0.0)),
        VariantType::Ref => Variant::Ref(None),
        VariantType::Region3 => Variant::Region3(Region3::new(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, 0.0),
        )),
        VariantType::Region3int16 => Variant::Region3int16(Region3int16::new(
            Vector3int16::new(0, 0, 0),
            Vector3int16::new(0, 0, 0),
        )),
        VariantType::SharedString => Variant::SharedString(SharedString::new(Vec::<u8>::new())),
        VariantType::UDim => Variant::UDim(UDim::new(0.0, 0.0)),
        VariantType::UDim2 => Variant::UDim2(UDim2::new(0.0, 0.0, 0.0, 0.0)),
        VariantType::UniqueId => Variant::UniqueId(UniqueId::default()),
        VariantType::Vector2 => Variant::Vector2(Vector2::new(0.0, 0.0)),
        VariantType::Vector2int16 => Variant::Vector2int16(Vector2int16::new(0, 0)),
        VariantType::Vector3 => Variant::Vector3(Vector3::new(0.0, 0.0, 0.0)),
        VariantType::Vector3int16 => Variant::Vector3int16(Vector3int16::new(0, 0, 0)),
        VariantType::SecurityCapabilities => Variant::SecurityCapabilities(SecurityCapabilities(0)),
        VariantType::Tags => Variant::Tags(Tags(Vec::new())),
        VariantType::Attributes => Variant::Attributes(Attributes::new()),
        VariantType::Enum => return None,
        VariantType::NetAssetRef | VariantType::AssetContentMap => return None,
        _ => return None,
    })
}

/// The transform-bearing property names that alias a class's `CFrame`.
const TRANSFORM_ALIASES: [&str; 3] = ["Position", "Orientation", "Rotation"];

/// Whether `name` is a property that views a transform-bearing class's
/// `CFrame`.
pub(crate) fn is_transform_alias(name: &str) -> bool {
    TRANSFORM_ALIASES.contains(&name)
}

/// The class families whose transform aliases a `CFrame`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TransformKind {
    /// `BasePart` and every part class: `MeshPart`, `Part`, `Terrain`, ...
    BasePart,
    /// `Attachment` and its subclass `Bone`.
    Attachment,
    /// `Camera`.
    Camera,
}

/// The transform family `class` belongs to, when it has a `CFrame`.
fn transform_kind(metadata: &dyn ScriptMetadata, class: &str) -> Option<TransformKind> {
    if class == "BasePart" || metadata.inherits(class, "BasePart") {
        Some(TransformKind::BasePart)
    } else if class == "Attachment" || metadata.inherits(class, "Attachment") {
        Some(TransformKind::Attachment)
    } else if class == "Camera" || metadata.inherits(class, "Camera") {
        Some(TransformKind::Camera)
    } else {
        None
    }
}

/// The live `CFrame` of a transform-bearing instance.
///
/// A stored value wins, then the declaration default; a `Camera` with neither
/// uses the documented rendering default. The aliases never read their own
/// stored values, so `CFrame` is the single source of truth.
fn transform_cframe(
    metadata: &dyn ScriptMetadata,
    instance: &rbx_dom::Instance,
    kind: TransformKind,
) -> CFrame {
    if let Some(Variant::CFrame(cframe)) = instance.get_property("CFrame") {
        return cframe;
    }
    if kind == TransformKind::Camera {
        return crate::camera_api::camera_cframe(instance);
    }
    match metadata.default_property(instance.class_name(), "CFrame") {
        Some(Variant::CFrame(cframe)) => cframe,
        _ => CFrame::IDENTITY,
    }
}

/// The live value of `Position`, `Orientation` or `Rotation` for an instance
/// whose transform is its `CFrame`.
///
/// `Position` is the frame's translation. `Orientation` is the YXZ Euler
/// triple in degrees (the `CFrame:ToOrientation` order) and `Rotation` is the
/// XYZ triple in degrees (the `CFrame.Angles` order), matching the public
/// property semantics. Returns `None` when `name` is not a transform alias of
/// `instance`.
#[must_use]
pub fn transform_property(
    metadata: &dyn ScriptMetadata,
    instance: &rbx_dom::Instance,
    name: &str,
) -> Option<Variant> {
    if !is_transform_alias(name) {
        return None;
    }
    let kind = transform_kind(metadata, instance.class_name())?;
    let cframe = transform_cframe(metadata, instance, kind);
    Some(match name {
        "Position" => Variant::Vector3(cframe.position()),
        "Orientation" => {
            let (rx, ry, rz) = cframe.to_orientation();
            Variant::Vector3(Vector3::new(
                rx.to_degrees(),
                ry.to_degrees(),
                rz.to_degrees(),
            ))
        }
        _ => {
            let (rx, ry, rz) = cframe.to_euler_angles_xyz();
            Variant::Vector3(Vector3::new(
                rx.to_degrees(),
                ry.to_degrees(),
                rz.to_degrees(),
            ))
        }
    })
}

/// The `CFrame` a write to a transform alias produces.
///
/// A `Position` write keeps the current rotation and replaces the
/// translation; an `Orientation` (YXZ) or `Rotation` (XYZ) write keeps the
/// current position and replaces the rotation. Returns `Ok(None)` when `name`
/// is not a transform alias of `class`, and a typed error when the value is
/// not a `Vector3`.
pub(crate) fn transform_cframe_write(
    metadata: &dyn ScriptMetadata,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
    value: &Variant,
) -> Result<Option<CFrame>, ScriptError> {
    if !is_transform_alias(name) {
        return Ok(None);
    }
    // Only transform-bearing classes view their `CFrame` through these names.
    // A `GuiObject` declares its own `Position` and `Rotation` properties, and
    // `Camera` exposes the three views as virtual aliases of `CFrame`.
    if transform_kind(metadata, class).is_none() {
        return Ok(None);
    }
    if let Some(spec) = metadata.property_spec(class, name)
        && !spec.writable
    {
        return Ok(None);
    }
    transform_cframe_value(metadata, instance, class, name, value).map(Some)
}

/// Builds the canonical `CFrame` for one transform-alias write.
fn transform_cframe_value(
    metadata: &dyn ScriptMetadata,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
    value: &Variant,
) -> Result<CFrame, ScriptError> {
    let Variant::Vector3(vector) = value else {
        return Err(ScriptError::InvalidPropertyType {
            property: name.to_owned(),
            expected: "Vector3",
        });
    };
    let kind = transform_kind(metadata, class).ok_or_else(|| ScriptError::UnknownMember {
        class: class.to_owned(),
        member: name.to_owned(),
    })?;
    let current = transform_cframe(metadata, instance, kind);
    Ok(match name {
        "Position" => CFrame::from_position(*vector) * current.rotation(),
        "Orientation" => {
            CFrame::from_orientation(
                vector.x.to_radians(),
                vector.y.to_radians(),
                vector.z.to_radians(),
            ) + current.position()
        }
        _ => {
            CFrame::from_euler_angles_xyz(
                vector.x.to_radians(),
                vector.y.to_radians(),
                vector.z.to_radians(),
            ) + current.position()
        }
    })
}

/// Converts and applies a script write to a transform alias.
///
/// Returns `Ok(false)` when `name` is not a `Position`, `Orientation` or
/// `Rotation` view of `instance`'s `CFrame`. A successful write stores only
/// the new `CFrame`, so the renderer and the physics mirror see one change.
pub(crate) fn write_transform_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    if !is_transform_alias(name) {
        return Ok(false);
    }
    let metadata = host.borrow().metadata.clone();
    if transform_kind(metadata.as_ref(), class).is_none() {
        return Ok(false);
    }
    let variant = lua_to_variant(lua, host, value, Some(VariantType::Vector3))?;
    let Some(cframe) = transform_cframe_write(metadata.as_ref(), instance, class, name, &variant)?
    else {
        return Ok(false);
    };
    instance.set_property("CFrame", Variant::CFrame(cframe))?;
    Ok(true)
}

/// The pixel sizes of the deprecated `Enum.FontSize` items, indexed by the
/// item's numeric value.
///
/// `FontSize` and `TextSize` are two views of one line-height value. Setting
/// `FontSize = Size18` writes `TextSize = 18`; reading `FontSize` after a
/// `TextSize` write reports the largest item not greater than the current
/// line height (the smallest item for a smaller line height).
const FONT_SIZE_PIXELS: [f32; 15] = [
    8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 18.0, 24.0, 36.0, 48.0, 28.0, 32.0, 42.0, 60.0, 96.0,
];

/// The `Enum.Font.Unknown` item value: a `FontFace` with no legacy enum.
const UNKNOWN_FONT: u32 = 100;

/// Whether `name` is one of the deprecated font aliases.
pub(crate) fn is_font_alias(name: &str) -> bool {
    matches!(name, "Font" | "FontSize")
}

/// The pixel size named by a `FontSize` item value.
pub fn font_size_pixels(value: u32) -> Option<f32> {
    FONT_SIZE_PIXELS.get(value as usize).copied()
}

/// The `FontSize` item value reported for a line height in pixels.
///
/// The enum item is the largest declared size not greater than `pixels`; a
/// value below `Size8` reports `Size8`, and a value above `Size96` reports
/// `Size96`.
pub fn font_size_value(pixels: f32) -> u32 {
    let mut chosen = 0;
    for (index, size) in FONT_SIZE_PIXELS.iter().enumerate() {
        if *size <= pixels + 1e-4 {
            chosen = index as u32;
        }
    }
    chosen
}

/// The family, weight and italic style the legacy `Enum.Font` item names.
///
/// The modern client ships most of these families as `FontFace` descriptors;
/// a name the content set does not provide falls back through the normal
/// family chain. `None` is `Enum.Font.Unknown`.
fn legacy_font_parts(value: u32) -> Option<(&'static str, u16, bool)> {
    Some(match value {
        0 => ("Arimo (Legacy)", 400, false),
        1 => ("Arimo", 400, false),
        2 => ("Arimo", 700, false),
        3 => ("Source Sans Pro", 400, false),
        4 => ("Source Sans Pro", 700, false),
        5 => ("Source Sans Pro", 300, false),
        6 => ("Source Sans Pro", 400, true),
        7 => ("Bodoni", 400, false),
        8 => ("Garamond", 400, false),
        9 => ("Comic Neue Angular", 400, false),
        10 => ("Roboto Mono", 400, false),
        11 => ("Highway Gothic", 400, false),
        12 => ("Zekton", 400, false),
        13 => ("Press Start 2P", 400, false),
        14 => ("Roman Antique", 400, false),
        15 => ("Accanthis ADF Std", 400, false),
        16 => ("Source Sans Pro", 600, false),
        17 => ("Gotham", 400, false),
        18 => ("Gotham", 500, false),
        19 => ("Gotham", 700, false),
        20 => ("Gotham", 900, false),
        21 => ("Amatic SC", 400, false),
        22 => ("Bangers", 400, false),
        23 => ("Creepster", 400, false),
        24 => ("Denk One", 400, false),
        25 => ("Fondamento", 400, false),
        26 => ("Fredoka One", 400, false),
        27 => ("Grenze Gotisch", 400, false),
        28 => ("Indie Flower", 400, false),
        29 => ("Josefin Sans", 400, false),
        30 => ("Jura", 400, false),
        31 => ("Kalam", 400, false),
        32 => ("Luckiest Guy", 400, false),
        33 => ("Merriweather", 400, false),
        34 => ("Michroma", 400, false),
        35 => ("Nunito", 400, false),
        36 => ("Oswald", 400, false),
        37 => ("Patrick Hand", 400, false),
        38 => ("Permanent Marker", 400, false),
        39 => ("Roboto", 400, false),
        40 => ("Roboto Condensed", 400, false),
        41 => ("Roboto Mono", 400, false),
        42 => ("Sarpanch", 400, false),
        43 => ("Special Elite", 400, false),
        44 => ("Titillium Web", 400, false),
        45 => ("Ubuntu", 400, false),
        46 => ("Builder Sans", 400, false),
        47 => ("Builder Sans", 500, false),
        48 => ("Builder Sans", 700, false),
        49 => ("Builder Sans", 800, false),
        50 => ("Arimo", 400, false),
        51 => ("Arimo", 700, false),
        _ => return None,
    })
}

/// The `FontFace` a `Font` item value names.
pub(crate) fn legacy_font_face(value: u32) -> Option<Font> {
    let (family, weight, italic) = legacy_font_parts(value)?;
    Some(Font {
        family: family.to_owned(),
        weight,
        style: if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
        cached_face_id: None,
    })
}

/// The `Enum.Font` item a `FontFace` names.
fn font_face_value(font: &Font) -> u32 {
    let family = font.family.trim().to_ascii_lowercase();
    if family.is_empty() || family.contains("://") {
        return UNKNOWN_FONT;
    }
    let normal = font.style == FontStyle::Normal;
    match family.as_str() {
        "arimo (legacy)" | "legacyarial" | "legacy" => 0,
        "source sans pro" | "sourcesanspro" | "source sans" => match (font.weight, normal) {
            (300, true) => 5,
            (400, true) => 3,
            (400, false) => 6,
            (600, true) => 16,
            (700, true) => 4,
            _ => UNKNOWN_FONT,
        },
        "arimo" => match font.weight {
            700 => 2,
            400 => 1,
            _ => UNKNOWN_FONT,
        },
        "builder sans" | "buildersans" => match (font.weight, normal) {
            (400, true) => 46,
            (500, true) => 47,
            (700, true) => 48,
            (800, true) => 49,
            _ => UNKNOWN_FONT,
        },
        "roboto mono" | "robotomono" => 10,
        "highway gothic" | "highwaygothic" => 11,
        "zekton" => 12,
        "press start 2p" | "pressstart2p" => 13,
        "roman antique" | "romanantique" => 14,
        "accanthis adf std" | "accanthisadfstd" => 15,
        "amatic sc" | "amaticsc" => 21,
        "bangers" => 22,
        "creepster" => 23,
        "denk one" | "denkone" => 24,
        "fondamento" => 25,
        "fredoka one" | "fredokaone" => 26,
        "grenze gotisch" | "grenzegotisch" => 27,
        "indie flower" | "indieflower" => 28,
        "josefin sans" | "josefinsans" => 29,
        "jura" => 30,
        "kalam" => 31,
        "luckiest guy" | "luckiestguy" => 32,
        "merriweather" => 33,
        "michroma" => 34,
        "nunito" => 35,
        "oswald" => 36,
        "patrick hand" | "patrickhand" => 37,
        "permanent marker" | "permanentmarker" => 38,
        "roboto" => 39,
        "roboto condensed" | "robotocondensed" => 40,
        "sarpanch" => 42,
        "special elite" | "specialelite" => 43,
        "titillium web" | "titilliumweb" => 44,
        "ubuntu" => 45,
        "balthazar" | "fantasy" => 14,
        "comic neue angular" | "comicneueangular" | "cartoon" => 9,
        "gotham" => match (font.weight, normal) {
            (400, true) => 17,
            (500, true) => 18,
            (700, true) => 19,
            (900, true) => 20,
            _ => UNKNOWN_FONT,
        },
        _ => UNKNOWN_FONT,
    }
}

/// The live value of `FontSize` or `Font` for a text object.
///
/// `TextSize` and `FontFace` are the source of truth; the legacy aliases are
/// computed views, matching the engine's `Position`/`CFrame` split.
pub fn font_alias_property(
    metadata: &dyn ScriptMetadata,
    instance: &rbx_dom::Instance,
    name: &str,
) -> Option<Variant> {
    if !is_font_alias(name) {
        return None;
    }
    let class = instance.class_name();
    metadata.property_spec(class, name)?;
    match name {
        "FontSize" => {
            let size = instance
                .get_property("TextSize")
                .or_else(|| metadata.default_property(class, "TextSize"))
                .and_then(|value| match value {
                    Variant::Float32(size) => Some(size),
                    Variant::Float64(size) => Some(size as f32),
                    _ => None,
                })
                .unwrap_or(8.0);
            Some(Variant::Enum(EnumValue(font_size_value(size))))
        }
        _ => {
            let face = instance
                .get_property("FontFace")
                .or_else(|| metadata.default_property(class, "FontFace"));
            let value = match face {
                Some(Variant::Font(font)) => font_face_value(&font),
                _ => UNKNOWN_FONT,
            };
            Some(Variant::Enum(EnumValue(value)))
        }
    }
}

/// Applies a write to `FontSize` or `Font`, updating the linked view.
pub(crate) fn write_font_alias(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    if !is_font_alias(name) {
        return Ok(false);
    }
    let metadata = host.borrow().metadata.clone();
    if metadata.property_spec(class, name).is_none() {
        return Ok(false);
    }
    let variant = lua_to_variant(lua, host, value, Some(VariantType::Enum))?;
    let Variant::Enum(EnumValue(number)) = variant else {
        return Err(ScriptError::InvalidPropertyType {
            property: name.to_owned(),
            expected: "a declared enum item",
        });
    };
    match name {
        "FontSize" => {
            let Some(size) = font_size_pixels(number) else {
                return Err(ScriptError::InvalidPropertyType {
                    property: name.to_owned(),
                    expected: "a declared enum item",
                });
            };
            instance.set_property("TextSize", Variant::Float32(size))?;
        }
        _ => {
            if let Some(font) = legacy_font_face(number) {
                instance.set_property("FontFace", Variant::Font(font))?;
            }
        }
    }
    instance.set_property(name, Variant::Enum(EnumValue(number)))?;
    flush(lua, host)?;
    Ok(true)
}

/// Resolves serialized legacy font properties after a file import.
///
/// An old tree may carry only `FontSize` (or only `Font`) while `TextSize`
/// (or `FontFace`) still holds its class default. The legacy value then wins.
/// When both are present the modern property is authoritative, so a file with
/// `TextSize = 20` keeps it instead of snapping to the nearest enum.
pub fn normalize_loaded_font_aliases(metadata: &dyn ScriptMetadata, root: &rbx_dom::Instance) {
    for instance in root.descendants() {
        let class = instance.class_name();
        if metadata.property_spec(class, "TextSize").is_none() {
            continue;
        }
        let default_size = match metadata.default_property(class, "TextSize") {
            Some(Variant::Float32(size)) => size,
            _ => 8.0,
        };
        let default_font = match metadata.default_property(class, "FontSize") {
            Some(Variant::Enum(EnumValue(value))) => value,
            _ => 0,
        };
        let default_face = match metadata.default_property(class, "FontFace") {
            Some(Variant::Font(font)) => Some(font),
            _ => None,
        };
        let text_size = match instance.get_property("TextSize") {
            Some(Variant::Float32(size)) => size,
            _ => default_size,
        };
        let font_size = match instance.get_property("FontSize") {
            Some(Variant::Enum(EnumValue(value))) => value,
            _ => default_font,
        };
        if (text_size - default_size).abs() <= 1e-4
            && font_size != default_font
            && let Some(size) = font_size_pixels(font_size)
        {
            let _ = instance.load_property("TextSize", Variant::Float32(size));
        }
        let face = match instance.get_property("FontFace") {
            Some(Variant::Font(font)) => font,
            _ => continue,
        };
        let face_is_default = default_face.as_ref().is_none_or(|default| *default == face);
        let font = match instance.get_property("Font") {
            Some(Variant::Enum(EnumValue(value))) => value,
            _ => continue,
        };
        if face_is_default
            && font != 0
            && let Some(face) = legacy_font_face(font)
        {
            let _ = instance.load_property("FontFace", Variant::Font(face));
        }
    }
}

/// Writes a reflected property, applying its access rules and declared type.
///
/// Returns `Ok(false)` when the class does not declare the property, so the
/// caller can keep the permissive stored-value path for a minimal metadata
/// fixture. A declared property that is not writable produces a typed error:
/// `NotScriptable` hides the name from script syntax, while `ReadOnly` reports
/// the read-only property.
pub(crate) fn write_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    let spec = {
        let metadata = host.borrow().metadata.clone();
        metadata.property_spec(class, name)
    };
    let Some(spec) = spec else {
        return Ok(false);
    };
    if !spec.writable {
        if spec.not_scriptable {
            return Err(ScriptError::UnknownMember {
                class: class.to_owned(),
                member: name.to_owned(),
            });
        }
        return Err(ScriptError::ReadOnlyProperty(name.to_owned()));
    }
    let Some(expected) = spec.value_type else {
        return Err(ScriptError::UnsupportedValue(format!(
            "property {name} has no script value type"
        )));
    };
    let metadata = host.borrow().metadata.clone();
    let variant = if expected == VariantType::Enum
        && let Value::String(text) = value
        && let Some(enum_name) = metadata.property_enum(class, name)
        && let Ok(item) = text.to_str().map(|text| text.to_string())
    {
        // Roblox's property setter accepts an enum item's name for a declared
        // enum property. A style rule folds the property's own name into the
        // value for a field it leaves at its default; that assignment keeps
        // the current item rather than failing the whole mount.
        match metadata
            .enum_items(&enum_name)
            .and_then(|items| items.into_iter().find(|(item_name, _)| item_name == &item))
        {
            Some((_, item_value)) => Variant::Enum(EnumValue(item_value)),
            None if item == name => return Ok(true),
            None => {
                return Err(ScriptError::UnsupportedValue(format!(
                    "string {item:?} for an enum"
                )));
            }
        }
    } else {
        match lua_to_variant(lua, host, value, Some(expected)) {
            Ok(variant) => variant,
            Err(error) => {
                if std::env::var_os("RUSTBLOX_DEBUG_WRITE").is_some() {
                    eprintln!(
                        "[api-write-fail] {class}.{name} value={} ({}) expected={expected:?}: {error}",
                        value.type_name(),
                        value.to_string().unwrap_or_default()
                    );
                }
                return Err(error);
            }
        }
    };
    let variant = crate::camera_api::clamp_property_write(host, class, name, variant)?;
    let variant = crate::terrain_api::clamp_property_write(class, name, variant)?;
    validate_enum_value(host, class, name, &variant)?;
    validate_reference(host, class, name, &variant)?;
    instance.set_property(name, variant)?;
    flush(lua, host)?;
    Ok(true)
}

/// Rejects an enum item that the property's enumeration does not declare.
fn validate_enum_value(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    name: &str,
    variant: &Variant,
) -> Result<(), ScriptError> {
    let Variant::Enum(EnumValue(number)) = variant else {
        return Ok(());
    };
    let metadata = host.borrow().metadata.clone();
    let Some(enum_name) = metadata.property_enum(class, name) else {
        return Ok(());
    };
    let Some(items) = metadata.enum_items(&enum_name) else {
        return Ok(());
    };
    if items.iter().any(|(_, value)| value == number) {
        return Ok(());
    }
    Err(ScriptError::InvalidPropertyType {
        property: name.to_owned(),
        expected: "a declared enum item",
    })
}

/// Rejects a reference whose class is not the property's declared class.
fn validate_reference(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    name: &str,
    variant: &Variant,
) -> Result<(), ScriptError> {
    let Variant::Ref(Some(referent)) = variant else {
        return Ok(());
    };
    let metadata = host.borrow().metadata.clone();
    let Some(expected) = metadata.property_class(class, name) else {
        return Ok(());
    };
    let Some(target) = host.borrow().instance(*referent) else {
        return Err(ScriptError::UnsupportedValue(format!(
            "property {name} names an instance outside this tree"
        )));
    };
    if host::is_a(metadata.as_ref(), target.class_name(), &expected) {
        return Ok(());
    }
    Err(ScriptError::InvalidPropertyType {
        property: name.to_owned(),
        expected: "an instance of the declared class",
    })
}

/// Resolves a reflected function or callback to a Luau function value.
///
/// A dedicated implementation is returned by the caller before this
/// fallback. Without one the member is still present: it is a function that
/// raises `<Class>.<Name> is not implemented` when called. An assigned
/// callback value takes precedence over the placeholder.
pub(crate) fn generic_member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
) -> Result<Option<Value>, ScriptError> {
    let (function, callback) = {
        let metadata = host.borrow().metadata.clone();
        (
            metadata.has_function(class, name),
            metadata.has_callback(class, name),
        )
    };
    if !function && !callback {
        return Ok(None);
    }
    let referent = instance.referent();
    if callback
        && let Some(value) = host
            .borrow()
            .callback_values
            .get(&(referent, name.to_owned()))
            .cloned()
    {
        return Ok(Some(Value::Function(value)));
    }
    let key = (class.to_owned(), name.to_owned());
    if let Some(value) = host.borrow().unimplemented_methods.get(&key).cloned() {
        return Ok(Some(Value::Function(value)));
    }
    let message = format!("{class}.{name} is not implemented");
    let value = lua.create_function(move |_, _: MultiValue| -> mlua::Result<()> {
        Err(mlua::Error::RuntimeError(message.clone()))
    })?;
    host.borrow_mut()
        .unimplemented_methods
        .insert(key, value.clone());
    Ok(Some(Value::Function(value)))
}

/// Whether the host answered `class`.`member` with the generic
/// not-implemented placeholder.
///
/// The coverage harness consults this after looking every reflected method
/// up, so it can report how many methods have dedicated behaviour.
pub(crate) fn member_unimplemented(
    host: &Rc<RefCell<HostState>>,
    class: &str,
    member: &str,
) -> bool {
    host.borrow()
        .unimplemented_methods
        .contains_key(&(class.to_owned(), member.to_owned()))
}

/// Writes a reflected callback member.
///
/// Returns `Ok(false)` when the name is not a declared callback. A callback
/// accepts a function or `nil`; an assigned function is what the member reads
/// back as.
pub(crate) fn write_callback(
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    class: &str,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    let declared = {
        let metadata = host.borrow().metadata.clone();
        metadata.has_callback(class, name)
    };
    if std::env::var_os("RUSTBLOX_DEBUG_WRITE").is_some() {
        eprintln!(
            "[callback] {class}.{name} declared={declared} value={}",
            value.type_name()
        );
    }
    if !declared {
        return Ok(false);
    }
    let referent = instance.referent();
    let key = (referent, name.to_owned());
    match value {
        Value::Nil => {
            host.borrow_mut().callback_values.remove(&key);
            host.borrow_mut().callback_core_owners.remove(&key);
            Ok(true)
        }
        Value::Function(function) => {
            let core = host.borrow().is_core_script_current();
            host.borrow_mut()
                .callback_values
                .insert(key.clone(), function.clone());
            host.borrow_mut().callback_core_owners.insert(key, core);
            Ok(true)
        }
        _ => Err(ScriptError::InvalidPropertyType {
            property: name.to_owned(),
            expected: "a function or nil",
        }),
    }
}

/// Drops callback values owned by a destroyed instance.
pub(crate) fn instance_destroyed(host: &Rc<RefCell<HostState>>, referent: rbx_variant::Ref) {
    host.borrow_mut()
        .callback_values
        .retain(|(owner, _), _| *owner != referent);
    host.borrow_mut()
        .collision_subscriptions
        .retain(|_, subscription| subscription.part != referent);
    crate::curve_api::instance_destroyed(host, referent);
    host.borrow_mut().constraints.forget(referent);
    host.borrow_mut().content_state.forget(referent);
}
