//! `EditableMesh` and `EditableImage` CPU objects.
//!
//! Behaviour follows Roblox's public class reference
//! (`https://create.roblox.com/docs/reference/engine/classes/EditableMesh` and
//! `.../classes/EditableImage`, `Roblox/creator-docs` revision
//! `7cbffff7aa3409302079631dc1035d53856f841c`):
//!
//! - mesh element IDs are stable and type-tagged; they are never reused, so a
//!   removed ID stays invalid and every later reference to it raises;
//! - a fresh face reuses the attribute IDs of a vertex that already belongs to
//!   a face, and creates auto-computed normal, `(0, 0)` UV and white color IDs
//!   for a vertex that does not;
//! - `FixedSize` meshes reject every topology change but accept value edits;
//! - an `EditableImage` stores RGBA8 pixels in a top-left-origin grid and
//!   cannot be resized after creation.
//!
//! Both objects are CPU representations. Nothing here uploads an edited mesh
//! or image to the renderer: an `EditableMesh` converted with
//! `AssetService:CreateMeshPartAsync` records the mesh bounds on the
//! `MeshPart` but does not draw its triangles, and an `EditableImage` is not
//! sampled by any texture path (the host has no `Content.fromObject`). The
//! drawing methods themselves run on the CPU and their pixels read back
//! exactly; anti-aliasing is accepted and ignored, so every drawn edge is
//! hard.

mod image;
mod mesh;

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Function, Lua, MultiValue, UserData, UserDataFields, UserDataMethods, Value};
use rbx_dom::Instance;
use rbx_math::{Color3, Vector2, Vector3};

use crate::enum_api::EnumItemData;
use crate::host::HostState;

pub(crate) use image::ImageState;
pub(crate) use mesh::MeshState;

/// Every `EditableMesh` function declared by the pinned API dump, except the
/// inherited `Object` members.
pub(super) const MESH_MEMBERS: [&str; 95] = [
    "AddBone",
    "AddColor",
    "AddFace",
    "AddNormal",
    "AddTriangle",
    "AddUV",
    "AddVertex",
    "BatchAdd",
    "BatchGetFaceAttributes",
    "BatchGetValues",
    "BatchGetVertexAttributes",
    "BatchGetVertexFaceAttributes",
    "BatchRemove",
    "BatchSetFaceAttributes",
    "BatchSetValues",
    "BatchSetVertexFaceAttributes",
    "Clear",
    "Destroy",
    "FindClosestPointOnSurface",
    "FindClosestVertex",
    "FindVerticesWithinSphere",
    "GetAdjacentFaces",
    "GetAdjacentVertices",
    "GetBoneByName",
    "GetBoneCFrame",
    "GetBoneIsVirtual",
    "GetBoneName",
    "GetBoneParent",
    "GetBones",
    "GetCenter",
    "GetColor",
    "GetColorAlpha",
    "GetColors",
    "GetFaceColors",
    "GetFaceNormals",
    "GetFaceUVs",
    "GetFaceVertices",
    "GetFaces",
    "GetFacesWithAttribute",
    "GetFacesWithColor",
    "GetFacesWithNormal",
    "GetFacesWithUV",
    "GetFacsCorrectivePose",
    "GetFacsCorrectivePoses",
    "GetFacsPose",
    "GetFacsPoses",
    "GetNormal",
    "GetNormals",
    "GetPosition",
    "GetSize",
    "GetUV",
    "GetUVs",
    "GetVertexBoneWeights",
    "GetVertexBones",
    "GetVertexColors",
    "GetVertexFaceColor",
    "GetVertexFaceNormal",
    "GetVertexFaceUV",
    "GetVertexFaces",
    "GetVertexNormals",
    "GetVertexUVs",
    "GetVertices",
    "GetVerticesWithAttribute",
    "GetVerticesWithColor",
    "GetVerticesWithNormal",
    "GetVerticesWithUV",
    "IdDebugString",
    "MergeVertices",
    "RaycastLocal",
    "RemoveBone",
    "RemoveFace",
    "RemoveUnused",
    "ResetNormal",
    "SetBoneCFrame",
    "SetBoneIsVirtual",
    "SetBoneName",
    "SetBoneParent",
    "SetColor",
    "SetColorAlpha",
    "SetFaceColors",
    "SetFaceNormals",
    "SetFaceUVs",
    "SetFaceVertices",
    "SetFacsBonePose",
    "SetFacsCorrectivePose",
    "SetFacsPose",
    "SetNormal",
    "SetPosition",
    "SetUV",
    "SetVertexBoneWeights",
    "SetVertexBones",
    "SetVertexFaceColor",
    "SetVertexFaceNormal",
    "SetVertexFaceUV",
    "Triangulate",
];

/// Every `EditableImage` function a place script may call. `DrawTriangle` is
/// declared `RobloxScript`-security, so the ordinary member lookup refuses it
/// before this module is consulted.
pub(super) const IMAGE_MEMBERS: [&str; 10] = [
    "Destroy",
    "DrawCircle",
    "DrawImage",
    "DrawImageProjected",
    "DrawImageTransformed",
    "DrawLine",
    "DrawRectangle",
    "ReadPixelsBuffer",
    "SampleImageProjected",
    "WritePixelsBuffer",
];

/// One live `EditableMesh` userdata.
pub(crate) struct EditableMeshData {
    pub(crate) host: Rc<RefCell<HostState>>,
    pub(crate) state: Rc<RefCell<MeshState>>,
}

/// One live `EditableImage` userdata.
pub(crate) struct EditableImageData {
    pub(crate) host: Rc<RefCell<HostState>>,
    pub(crate) state: Rc<RefCell<ImageState>>,
}

impl UserData for EditableMeshData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "EditableMesh");
        fields.add_field_method_get("FixedSize", |_, this| Ok(this.state.borrow().fixed_size));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, _, ()| {
            Ok("EditableMesh".to_owned())
        });
        for name in MESH_MEMBERS {
            methods.add_method(name, |lua, this, args: MultiValue| {
                let args: Vec<Value> = args.into_iter().collect();
                mesh::call(lua, &this.host, &this.state, name, &args)
            });
        }
        for name in ["IsA", "isA"] {
            methods.add_method(name, |_, this, class: String| {
                let metadata = this.host.borrow().metadata.clone();
                Ok(crate::host::is_a(metadata.as_ref(), "EditableMesh", &class))
            });
        }
    }
}

impl UserData for EditableImageData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "EditableImage");
        fields.add_field_method_get("Size", |lua, this| {
            let state = this.state.borrow();
            crate::datatypes::create_userdata(
                lua,
                Vector2::new(state.width as f32, state.height as f32),
            )
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(mlua::MetaMethod::ToString, |_, _, ()| {
            Ok("EditableImage".to_owned())
        });
        for name in IMAGE_MEMBERS {
            methods.add_method(name, |lua, this, args: MultiValue| {
                let args: Vec<Value> = args.into_iter().collect();
                image::call(lua, &this.host, &this.state, name, &args)
            });
        }
        for name in ["IsA", "isA"] {
            methods.add_method(name, |_, this, class: String| {
                let metadata = this.host.borrow().metadata.clone();
                Ok(crate::host::is_a(
                    metadata.as_ref(),
                    "EditableImage",
                    &class,
                ))
            });
        }
    }
}

/// Creates an `EditableMesh` userdata from a state value.
pub(crate) fn create_mesh(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    state: MeshState,
) -> mlua::Result<Value> {
    let data = EditableMeshData {
        host: Rc::clone(host),
        state: Rc::new(RefCell::new(state)),
    };
    Ok(Value::UserData(lua.create_userdata(data)?))
}

/// Creates an `EditableImage` userdata from a state value.
pub(crate) fn create_image(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    state: ImageState,
) -> mlua::Result<Value> {
    let data = EditableImageData {
        host: Rc::clone(host),
        state: Rc::new(RefCell::new(state)),
    };
    Ok(Value::UserData(lua.create_userdata(data)?))
}

/// A blank editable mesh.
pub(crate) fn blank_mesh(fixed_size: bool) -> MeshState {
    MeshState::new(fixed_size)
}

/// A deep copy of `state` with the requested fixed-size flag.
pub(crate) fn cloned_mesh(state: &MeshState, fixed_size: bool) -> MeshState {
    let mut copy = state.clone();
    copy.fixed_size = fixed_size;
    copy
}

/// A blank editable image.
pub(crate) fn blank_image(width: usize, height: usize) -> ImageState {
    ImageState::new(width, height)
}

/// A deep copy of an editable image.
pub(crate) fn cloned_image(state: &ImageState) -> ImageState {
    state.clone()
}

/// The mesh state behind an `EditableMesh` value.
pub(crate) fn mesh_state(value: &Value) -> Option<Rc<RefCell<MeshState>>> {
    let Value::UserData(userdata) = value else {
        return None;
    };
    userdata
        .borrow::<EditableMeshData>()
        .ok()
        .map(|data| Rc::clone(&data.state))
}

/// The image state behind an `EditableImage` value.
pub(crate) fn image_state(value: &Value) -> Option<Rc<RefCell<ImageState>>> {
    let Value::UserData(userdata) = value else {
        return None;
    };
    userdata
        .borrow::<EditableImageData>()
        .ok()
        .map(|data| Rc::clone(&data.state))
}

/// The axis-aligned bounds of a mesh: `(center, size)` in local space.
pub(crate) fn mesh_bounds(state: &MeshState) -> (Vector3, Vector3) {
    if state.vertices.is_empty() {
        return (Vector3::ZERO, Vector3::ZERO);
    }
    let mut minimum = Vector3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
    let mut maximum = Vector3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for position in state.vertices.values() {
        minimum = minimum.min(*position);
        maximum = maximum.max(*position);
    }
    let size = maximum - minimum;
    (minimum + size * 0.5, size)
}

/// The member function a materialised (tree) `EditableMesh` or
/// `EditableImage` instance answers for `key`.
///
/// Real editable objects are userdata produced by `AssetService`, not
/// instances, but the reflection coverage harness materialises every class
/// and looks its members up on the instance. The functions created here
/// dispatch on their receiver and raise a typed error when they are not
/// called on the editable object.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let (class, member) = static_member(instance.class_name(), key)?;
    if let Some(function) = host
        .borrow()
        .functions
        .editable_methods
        .get(member)
        .cloned()
    {
        return Some(function);
    }
    let function = lua
        .create_function(move |lua, args: MultiValue| dispatch(lua, class, member, args))
        .ok()?;
    if let Ok(mut state) = host.try_borrow_mut() {
        state
            .functions
            .editable_methods
            .insert(member, function.clone());
    }
    Some(function)
}

/// The dispatch behind a materialised instance's editable member.
fn dispatch(
    lua: &Lua,
    class: &'static str,
    member: &'static str,
    args: MultiValue,
) -> mlua::Result<MultiValue> {
    let mut args = args.into_iter();
    let Some(receiver) = args.next() else {
        return Err(mlua::Error::RuntimeError(format!(
            "Editable{0} member {member} missing its receiver",
            &class[8..]
        )));
    };
    let rest: Vec<Value> = args.collect();
    let Value::UserData(userdata) = &receiver else {
        return Err(mlua::Error::RuntimeError(format!(
            "Editable{0}:{member} expects an {class}",
            &class[8..]
        )));
    };
    if class == "EditableMesh" {
        if let Ok(data) = userdata.borrow::<EditableMeshData>() {
            return mesh::call(lua, &data.host, &data.state, member, &rest);
        }
    } else if let Ok(data) = userdata.borrow::<EditableImageData>() {
        return image::call(lua, &data.host, &data.state, member, &rest);
    }
    Err(mlua::Error::RuntimeError(format!(
        "Editable{0}:{member} expects an {class}",
        &class[8..]
    )))
}

/// The static class and member name for a declared editable member.
fn static_member(class: &str, key: &str) -> Option<(&'static str, &'static str)> {
    match class {
        "EditableMesh" => MESH_MEMBERS
            .iter()
            .copied()
            .find(|name| *name == key)
            .map(|name| ("EditableMesh", name)),
        "EditableImage" => IMAGE_MEMBERS
            .iter()
            .copied()
            .find(|name| *name == key)
            .map(|name| ("EditableImage", name)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

/// A required argument, or the documented invalid-argument error.
pub(super) fn required<'a>(
    args: &'a [Value],
    index: usize,
    member: &str,
) -> mlua::Result<&'a Value> {
    match args.get(index) {
        None | Some(Value::Nil) => Err(mlua::Error::RuntimeError(format!(
            "missing argument #{} to '{member}'",
            index + 1
        ))),
        Some(value) => Ok(value),
    }
}

/// An optional argument; `nil` and an absent argument both read as `None`.
pub(super) fn optional(args: &[Value], index: usize) -> Option<&Value> {
    match args.get(index) {
        None | Some(Value::Nil) => None,
        Some(value) => Some(value),
    }
}

/// The standard invalid-argument error for one argument.
pub(super) fn invalid_argument(member: &str, index: usize, expected: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "invalid argument #{} to '{member}' ({expected} expected)",
        index + 1
    ))
}

/// Reads a `Vector3` argument.
pub(super) fn vector3_argument(
    args: &[Value],
    index: usize,
    member: &str,
) -> mlua::Result<Vector3> {
    let value = required(args, index, member)?;
    crate::datatypes::userdata::<Vector3>(value, "Vector3")
        .map_err(|_| invalid_argument(member, index, "Vector3"))
}

/// Reads a `Vector2` argument.
pub(super) fn vector2_argument(
    args: &[Value],
    index: usize,
    member: &str,
) -> mlua::Result<Vector2> {
    let value = required(args, index, member)?;
    crate::datatypes::userdata::<Vector2>(value, "Vector2")
        .map_err(|_| invalid_argument(member, index, "Vector2"))
}

/// Reads a `Color3` argument.
pub(super) fn color3_argument(args: &[Value], index: usize, member: &str) -> mlua::Result<Color3> {
    let value = required(args, index, member)?;
    crate::datatypes::userdata::<Color3>(value, "Color3")
        .map_err(|_| invalid_argument(member, index, "Color3"))
}

/// Reads a `CFrame` argument.
pub(super) fn cframe_argument(
    args: &[Value],
    index: usize,
    member: &str,
) -> mlua::Result<rbx_math::CFrame> {
    let value = required(args, index, member)?;
    crate::datatypes::userdata::<rbx_math::CFrame>(value, "CFrame")
        .map_err(|_| invalid_argument(member, index, "CFrame"))
}

/// Reads a number argument.
pub(super) fn number_argument(args: &[Value], index: usize, member: &str) -> mlua::Result<f32> {
    let value = required(args, index, member)?;
    crate::datatypes::number(value).map_err(|_| invalid_argument(member, index, "number"))
}

/// Reads a number argument, using `default` when absent or `nil`.
pub(super) fn number_or(
    args: &[Value],
    index: usize,
    member: &str,
    default: f32,
) -> mlua::Result<f32> {
    match optional(args, index) {
        None => Ok(default),
        Some(value) => {
            crate::datatypes::number(value).map_err(|_| invalid_argument(member, index, "number"))
        }
    }
}

/// Reads an integer ID argument.
pub(super) fn integer_argument(args: &[Value], index: usize, member: &str) -> mlua::Result<i64> {
    match required(args, index, member)? {
        Value::Integer(number) => Ok(*number),
        Value::Number(number)
            if number.is_finite()
                && number.fract() == 0.0
                && *number >= -(2f64.powi(62))
                && *number <= 2f64.powi(62) =>
        {
            Ok(*number as i64)
        }
        _ => Err(invalid_argument(member, index, "int64")),
    }
}

/// Reads a string argument.
pub(super) fn string_argument(args: &[Value], index: usize, member: &str) -> mlua::Result<String> {
    match required(args, index, member)? {
        Value::String(text) => text
            .to_str()
            .map(|text| text.to_string())
            .map_err(|_| invalid_argument(member, index, "string")),
        _ => Err(invalid_argument(member, index, "string")),
    }
}

/// Reads a table argument.
pub(super) fn table_argument<'a>(
    args: &'a [Value],
    index: usize,
    member: &str,
) -> mlua::Result<&'a mlua::Table> {
    match required(args, index, member)? {
        Value::Table(table) => Ok(table),
        _ => Err(invalid_argument(member, index, "table")),
    }
}

/// Reads a boolean argument.
pub(super) fn boolean_argument(args: &[Value], index: usize, member: &str) -> mlua::Result<bool> {
    match required(args, index, member)? {
        Value::Boolean(value) => Ok(*value),
        _ => Err(invalid_argument(member, index, "boolean")),
    }
}

/// Reads an enum item argument of `enum_name`.
pub(super) fn enum_argument(
    args: &[Value],
    index: usize,
    enum_name: &str,
    member: &str,
) -> mlua::Result<u32> {
    let value = required(args, index, member)?;
    enum_value_of(value, enum_name).ok_or_else(|| invalid_argument(member, index, enum_name))
}

/// Reads an enum item argument, using `default` when absent or `nil`.
pub(super) fn enum_or(
    args: &[Value],
    index: usize,
    enum_name: &str,
    member: &str,
    default: u32,
) -> mlua::Result<u32> {
    match optional(args, index) {
        None => Ok(default),
        Some(value) => enum_value_of(value, enum_name)
            .ok_or_else(|| invalid_argument(member, index, enum_name)),
    }
}

/// The numeric value of an `Enum.<enum_name>` item, if the value is one.
fn enum_value_of(value: &Value, enum_name: &str) -> Option<u32> {
    let Value::UserData(userdata) = value else {
        return None;
    };
    let item = userdata.borrow::<EnumItemData>().ok()?;
    (item.enum_name == enum_name).then_some(item.value)
}

/// The values of a Lua array argument.
pub(super) fn array_values(
    table: &mlua::Table,
    member: &str,
    index: usize,
) -> mlua::Result<Vec<Value>> {
    let length = table.raw_len();
    let mut values = Vec::with_capacity(length);
    for position in 1..=length {
        values.push(
            table
                .raw_get::<Value>(position)
                .map_err(|_| invalid_argument(member, index, "table"))?,
        );
    }
    Ok(values)
}
