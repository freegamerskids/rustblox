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
//! - an event resolves to an `RBXScriptSignal`.
//!
//! The module also owns the value bridge used by the ordinary property path,
//! so a declared type without a Luau representation reads as `nil` instead of
//! failing the access.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Lua, MultiValue, Value};
use rbx_variant::{
    Attributes, Axes, BrickColor, CFrame, Color3, Color3uint8, ColorSequence, Content, ContentId,
    EnumValue, Faces, Font, NumberRange, NumberSequence, ProtectedString, Ray, Rect, Region3,
    Region3int16, SecurityCapabilities, SharedString, Tags, UDim, UDim2, UniqueId, Variant,
    VariantType, Vector2, Vector2int16, Vector3, Vector3int16,
};

use crate::convert::{lua_to_variant, variant_to_lua};
use crate::enum_api;
use crate::error::ScriptError;
use crate::host::{self, HostState, flush};
use crate::metadata::{PropertySpec, ScriptMetadata};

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
    match metadata.default_property(&instance.class_name(), "CFrame") {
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
    let kind = transform_kind(metadata, &instance.class_name())?;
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
    let Some(spec) = metadata.property_spec(class, name) else {
        // A virtual alias: `Camera` exposes the three views even though the
        // database declares only `CFrame`.
        if transform_kind(metadata, class).is_none() {
            return Ok(None);
        }
        return transform_cframe_value(metadata, instance, class, name, value).map(Some);
    };
    if !spec.writable {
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
    let variant = lua_to_variant(lua, host, value, Some(expected))?;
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
    if host::is_a(metadata.as_ref(), &target.class_name(), &expected) {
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
            Ok(true)
        }
        Value::Function(function) => {
            host.borrow_mut()
                .callback_values
                .insert(key, function.clone());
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
}
