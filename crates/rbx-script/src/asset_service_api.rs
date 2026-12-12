//! `AssetService` local operations and typed remote failures.
//!
//! The public class reference
//! (`https://create.roblox.com/docs/reference/engine/classes/AssetService`)
//! splits this service in two:
//!
//! - operations that build a local instance from content
//!   (`CreateMeshPartAsync`, `CreateSurfaceAppearanceAsync`), which work here
//!   because the dom stores the content reference and the renderer loads it;
//! - operations that need Roblox's asset, place, upload or audio services or
//!   the editable-content classes (`CreateEditableImage*`, `CreateAsset*`,
//!   `CreatePlace*`, `SavePlaceAsync`, `LoadAssetAsync`, the search and
//!   package queries). A live client cannot perform those offline, so each
//!   raises the reference client's own error message where one is observable,
//!   or a typed failure naming the missing service.
//!
//! Members the reference client gates behind a feature flag keep its exact
//! gate message: `AssetService::CreateTextureAsync is not yet enabled` and
//! `AssetService:GetComposedDecalLayers is not yet enabled`.
//!
//! `ComposeDecalAsync` validates the documented layer format first (it is the
//! part of the call the client performs locally) and then fails because the
//! composed texture pack is created through the asset service.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value};
use rbx_variant::{Content, ContentId, EnumValue, Variant};

use crate::error::{IntoLuaResult, ScriptError};
use crate::host::{self, HostState};
use crate::instance_api::{self, InstanceData};

/// Requires an `AssetService` receiver.
fn asset_service(this: &AnyUserData, member: &str) -> mlua::Result<()> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects an AssetService")))?;
    if data.instance.class_name() != "AssetService" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is an AssetService method"
        )));
    }
    Ok(())
}

/// A typed failure for a member that needs a service this client does not run.
fn remote(member: &str, service: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "AssetService:{member} requires the Roblox {service}, which this client does not have"
    ))
}

/// The reference client's feature-gate error.
fn not_enabled(member: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!("AssetService:{member} is not yet enabled"))
}

/// Reads a content argument as a URI string.
fn content_argument(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    member: &str,
) -> mlua::Result<String> {
    match crate::convert::lua_to_variant(lua, host, value, None) {
        Ok(Variant::String(text)) => Ok(text),
        Ok(Variant::ContentId(content)) => Ok(content.0),
        Ok(Variant::Content(Content::Uri(uri))) => Ok(uri),
        _ => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Content expected)"
        ))),
    }
}

/// Reads an enum item argument of `enum_name`.
fn enum_argument(value: &Value, enum_name: &str, member: &str) -> mlua::Result<u32> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.{enum_name} expected)"
        )));
    };
    let item = userdata
        .borrow::<crate::enum_api::EnumItemData>()
        .map_err(|_| {
            mlua::Error::RuntimeError(format!(
                "invalid argument to '{member}' (Enum.{enum_name} expected)"
            ))
        })?;
    if item.enum_name != enum_name {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.{enum_name} expected)"
        )));
    }
    Ok(item.value)
}

/// Whether the host is a client context.
fn is_client(host: &Rc<RefCell<HostState>>) -> bool {
    host.borrow().kind == crate::ScriptContextKind::Client
}

/// Creates a detached instance and returns it as a Lua value.
fn create_instance(host: &Rc<RefCell<HostState>>, class: &str) -> mlua::Result<rbx_dom::Instance> {
    let dom = Rc::clone(&host.borrow().dom);
    dom.new_instance_with_parent(class, None).lua()
}

/// Sets one property on a freshly created host instance.
fn set_property(instance: &rbx_dom::Instance, name: &str, value: Variant) -> mlua::Result<()> {
    instance.set_property(name, value).lua()
}

/// Reads the `.Size` option of an editable image's options table.
///
/// A blank image defaults to the documented 512×512. The pinned client's
/// coarse validation rejects a component of 16384 or more; the documented
/// `EditableImage.Size` maximum of 1024 is enforced here too.
fn editable_image_size(
    options: Option<&Table>,
    member: &str,
) -> mlua::Result<Option<rbx_math::Vector2>> {
    let Some(options) = options else {
        return Ok(None);
    };
    let mut requested = None;
    for pair in options.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::String(key) = key else {
            continue;
        };
        let key = key.to_str()?.to_string();
        match key.as_str() {
            "Size" => {
                let Value::UserData(userdata) = &value else {
                    return Err(mlua::Error::RuntimeError(
                        "AssetService:CreateEditableImage: Size Val should be a Vector2".to_owned(),
                    ));
                };
                let size = userdata
                    .borrow::<crate::datatypes::LuaType<rbx_math::Vector2>>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(
                            "AssetService:CreateEditableImage: Size Val should be a Vector2"
                                .to_owned(),
                        )
                    })?;
                if size.x <= 0.0 || size.y <= 0.0 {
                    return Err(mlua::Error::RuntimeError(
                        "AssetService:CreateEditableImage expects size.X and size.Y to be positive"
                            .to_owned(),
                    ));
                }
                if size.x >= 16_384.0 || size.y >= 16_384.0 {
                    return Err(mlua::Error::RuntimeError(
                        "AssetService:CreateEditableImage expects size.X and size.Y to be less than 16384"
                            .to_owned(),
                    ));
                }
                if size.x > crate::editable::ImageState::MAX_DIMENSION as f32
                    || size.y > crate::editable::ImageState::MAX_DIMENSION as f32
                {
                    return Err(mlua::Error::RuntimeError(
                        "AssetService:CreateEditableImage expects size.X and size.Y to be at most 1024"
                            .to_owned(),
                    ));
                }
                requested = Some(size.0);
            }
            other => {
                let _ = member;
                return Err(mlua::Error::RuntimeError(format!(
                    "AssetService:CreateEditableImage: Unknown option parameter: {other}"
                )));
            }
        }
    }
    Ok(requested)
}

/// Reads the `FixedSize` option of an editable mesh's options table.
fn editable_mesh_options(options: Option<&Table>) -> mlua::Result<Option<bool>> {
    let Some(options) = options else {
        return Ok(None);
    };
    let mut fixed_size = None;
    for pair in options.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::String(key) = key else {
            continue;
        };
        let key = key.to_str()?.to_string();
        match key.as_str() {
            "FixedSize" => {
                let Value::Boolean(value) = value else {
                    return Err(mlua::Error::RuntimeError(
                        "AssetService:CreateEditableMesh: FixedSize Val should be a bool"
                            .to_owned(),
                    ));
                };
                fixed_size = Some(value);
            }
            other => {
                return Err(mlua::Error::RuntimeError(format!(
                    "AssetService:CreateEditableMesh: Unknown option parameter: {other}"
                )));
            }
        }
    }
    Ok(fixed_size)
}

/// A typed failure for editable content this host cannot decode.
///
/// An `EditableMesh`/`EditableImage` object is the only supported source: a
/// mesh or image asset URI needs the asset service's mesh and image decoders,
/// which the script host does not run.
fn editable_content_failure(member: &str, content: &Value, kind: &str) -> mlua::Error {
    if matches!(content, Value::Nil) {
        return mlua::Error::RuntimeError(format!("AssetService:{member} requires {kind} content"));
    }
    mlua::Error::RuntimeError(format!(
        "AssetService:{member} requires a decoded {kind} asset, which this client's asset service does not provide for this content"
    ))
}

/// Installs the `AssetService` member functions into the context.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: Vec<(&'static str, mlua::Function)> = Vec::new();

    // Local instance construction.
    let create_mesh_part = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua, (this, mesh_content, options): (AnyUserData, Value, Option<Table>)| {
                asset_service(&this, "CreateMeshPartAsync")?;
                // An edited mesh is displayed through a new `MeshPart`: the
                // part takes the mesh's axis-aligned bounds as its size. The
                // mesh has no `Content` object representation here, so the
                // part carries no mesh id and its triangles are not drawn.
                let editable_mesh = crate::editable::mesh_state(&mesh_content);
                let mesh = match &editable_mesh {
                    Some(_) => String::new(),
                    None => {
                        let mesh =
                            content_argument(lua, &host, &mesh_content, "CreateMeshPartAsync")?;
                        if mesh.is_empty() {
                            return Err(mlua::Error::RuntimeError(
                                "AssetService:CreateMeshPartAsync meshContent is empty".to_owned(),
                            ));
                        }
                        mesh
                    }
                };
                let part = create_instance(&host, "MeshPart")?;
                if let Some(state) = &editable_mesh {
                    let (_, size) = crate::editable::mesh_bounds(&state.borrow());
                    set_property(&part, "Size", Variant::Vector3(size))?;
                    part.load_property("MeshSize", Variant::Vector3(size))
                        .lua()?;
                }
                set_property(&part, "MeshId", Variant::ContentId(ContentId(mesh)))?;
                if let Some(options) = options {
                    let value = options.get::<Value>("CollisionFidelity")?;
                    if !matches!(value, Value::Nil) {
                        let value =
                            enum_argument(&value, "CollisionFidelity", "CreateMeshPartAsync")?;
                        set_property(&part, "CollisionFidelity", Variant::Enum(EnumValue(value)))?;
                    }
                    let value = options.get::<Value>("RenderFidelity")?;
                    if !matches!(value, Value::Nil) {
                        let value = enum_argument(&value, "RenderFidelity", "CreateMeshPartAsync")?;
                        set_property(&part, "RenderFidelity", Variant::Enum(EnumValue(value)))?;
                    }
                    let value = options.get::<Value>("FluidFidelity")?;
                    if !matches!(value, Value::Nil) {
                        let value = enum_argument(&value, "FluidFidelity", "CreateMeshPartAsync")?;
                        set_property(&part, "FluidFidelity", Variant::Enum(EnumValue(value)))?;
                    }
                }
                let value = instance_api::instance_value(lua, &host, &part)?;
                host::flush(lua, &host)?;
                Ok(Value::UserData(value))
            },
        )?
    };
    let create_surface_appearance = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (this, content): (AnyUserData, Table)| {
            asset_service(&this, "CreateSurfaceAppearanceAsync")?;
            let appearance = create_instance(&host, "SurfaceAppearance")?;
            for (key, property) in [
                ("ColorMap", "ColorMapContent"),
                ("MetalnessMap", "MetalnessMapContent"),
                ("NormalMap", "NormalMapContent"),
                ("RoughnessMap", "RoughnessMapContent"),
                ("EmissiveMask", "EmissiveMaskContent"),
            ] {
                let value = content.get::<Value>(key)?;
                if matches!(value, Value::Nil) {
                    continue;
                }
                let uri = content_argument(lua, &host, &value, "CreateSurfaceAppearanceAsync")?;
                set_property(&appearance, property, Variant::Content(Content::Uri(uri)))?;
            }
            let value = instance_api::instance_value(lua, &host, &appearance)?;
            host::flush(lua, &host)?;
            Ok(Value::UserData(value))
        })?
    };

    // Editable-content creation validates its documented options and builds
    // the CPU object. A blank image is 512×512 unless the options ask for a
    // documented size; the async variants copy an existing editable object.
    let create_editable_image = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (this, options): (AnyUserData, Option<Table>)| {
            asset_service(&this, "CreateEditableImage")?;
            let size = editable_image_size(options.as_ref(), "CreateEditableImage")?
                .unwrap_or_else(|| rbx_math::Vector2::new(512.0, 512.0));
            let image = crate::editable::blank_image(size.x as usize, size.y as usize);
            crate::editable::create_image(lua, &host, image)
        })?
    };
    let create_editable_image_async = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua, (this, content, options): (AnyUserData, Value, Option<Table>)| {
                asset_service(&this, "CreateEditableImageAsync")?;
                // `EditableImage` cannot be resized; the async creation has no
                // options, so asking for a size is refused rather than
                // silently producing a copy of the source's size.
                if editable_image_size(options.as_ref(), "CreateEditableImageAsync")?.is_some() {
                    return Err(mlua::Error::RuntimeError(
                        "AssetService:CreateEditableImageAsync: Size is not a supported option"
                            .to_owned(),
                    ));
                }
                // The documented object source is `Content.fromObject`; the
                // host has no `Content` datatype, so a script passes the
                // editable image itself.
                match crate::editable::image_state(&content) {
                    Some(state) => {
                        let image = crate::editable::cloned_image(&state.borrow());
                        crate::editable::create_image(lua, &host, image)
                    }
                    None => Err(editable_content_failure(
                        "CreateEditableImageAsync",
                        &content,
                        "image",
                    )),
                }
            },
        )?
    };
    let create_editable_mesh = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (this, options): (AnyUserData, Option<Table>)| {
            asset_service(&this, "CreateEditableMesh")?;
            // The reference always returns an empty, resizable mesh here;
            // `FixedSize` is only an option of the async creation.
            let _ = editable_mesh_options(options.as_ref())?;
            let mesh = crate::editable::blank_mesh(false);
            crate::editable::create_mesh(lua, &host, mesh)
        })?
    };
    let create_editable_mesh_async = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua, (this, content, options): (AnyUserData, Value, Option<Table>)| {
                asset_service(&this, "CreateEditableMeshAsync")?;
                let fixed_size = editable_mesh_options(options.as_ref())?.unwrap_or(true);
                match crate::editable::mesh_state(&content) {
                    Some(state) => {
                        let mesh = crate::editable::cloned_mesh(&state.borrow(), fixed_size);
                        crate::editable::create_mesh(lua, &host, mesh)
                    }
                    None => Err(editable_content_failure(
                        "CreateEditableMeshAsync",
                        &content,
                        "mesh",
                    )),
                }
            },
        )?
    };

    // Decal creation and composition are documented over EditableImage
    // content, which this host does not install. The argument validation runs
    // first so a malformed call reports the documented message.
    let create_decal = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (this, content): (AnyUserData, Table)| {
            asset_service(&this, "CreateDecalAsync")?;
            let mut maps = 0;
            for key in [
                "TextureContent",
                "NormalMapContent",
                "MetalnessMapContent",
                "RoughnessMapContent",
            ] {
                let value = content.get::<Value>(key)?;
                if matches!(value, Value::Nil) {
                    continue;
                }
                let _ = content_argument(lua, &host, &value, "CreateDecalAsync")?;
                maps += 1;
            }
            if maps == 0 {
                return Err(mlua::Error::RuntimeError(
                    "AssetService:CreateDecalAsync: at least one supported content map is required"
                        .to_owned(),
                ));
            }
            Err::<Value, _>(mlua::Error::RuntimeError(
                "AssetService:CreateDecalAsync: each map must be Content containing an EditableImage"
                    .to_owned(),
            ))
        })?
    };
    let compose_decal = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua, (this, decal, layers): (AnyUserData, Value, Table)| -> mlua::Result<()> {
                asset_service(&this, "ComposeDecalAsync")?;
                let Value::UserData(decal) = &decal else {
                    return Err(mlua::Error::RuntimeError(
                        "AssetService:ComposeDecalAsync Decal cannot be nil.".to_owned(),
                    ));
                };
                let decal = decal
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(
                            "AssetService:ComposeDecalAsync Decal is not valid.".to_owned(),
                        )
                    })?
                    .instance
                    .clone();
                if decal.class_name() != "Decal" {
                    return Err(mlua::Error::RuntimeError(
                        "AssetService:ComposeDecalAsync Decal is not valid.".to_owned(),
                    ));
                }
                let mut layer_count = 0;
                for pair in layers.clone().sequence_values::<Value>() {
                    let layer = pair?;
                    let Value::Table(layer) = layer else {
                        return Err(mlua::Error::RuntimeError(
                            "AssetService:ComposeDecalAsync Layer must be of type Table".to_owned(),
                        ));
                    };
                    let mut has_map = false;
                    for pair in layer.clone().pairs::<Value, Value>() {
                        let (key, value) = pair?;
                        let Value::String(key) = key else {
                            continue;
                        };
                        let key = key.to_str()?.to_string();
                        match key.as_str() {
                            "ColorMap"
                            | "RoughnessMap"
                            | "MetalnessMap"
                            | "NormalMap"
                            | "EmissiveMap" => {
                                let _ = content_argument(
                                    lua,
                                    &host,
                                    &value,
                                    "ComposeDecalAsync",
                                )?;
                                has_map = true;
                            }
                            "UVScale" | "UVOffset" => {
                                let Value::UserData(userdata) = &value else {
                                    return Err(mlua::Error::RuntimeError(format!(
                                        "AssetService:ComposeDecalAsync Key '{key}' should be of type Vector2"
                                    )));
                                };
                                let vector = userdata
                                    .borrow::<crate::datatypes::LuaType<rbx_math::Vector2>>()
                                    .map_err(|_| {
                                        mlua::Error::RuntimeError(format!(
                                            "AssetService:ComposeDecalAsync Key '{key}' should be of type Vector2"
                                        ))
                                    })?;
                                if key == "UVScale"
                                    && (vector.x <= 0.0
                                        || vector.y <= 0.0
                                        || vector.x > 1.0
                                        || vector.y > 1.0)
                                {
                                    return Err(mlua::Error::RuntimeError(
                                        "AssetService:ComposeDecalAsync Key 'UVScale' must have UVScale components in (0, 1]".to_owned(),
                                    ));
                                }
                                if key == "UVOffset"
                                    && (vector.x < -1.0
                                        || vector.y < -1.0
                                        || vector.x > 1.0
                                        || vector.y > 1.0)
                                {
                                    return Err(mlua::Error::RuntimeError(
                                        "AssetService:ComposeDecalAsync Key 'UVOffset' must have UVOffset components in [-1, 1]".to_owned(),
                                    ));
                                }
                            }
                            other => {
                                return Err(mlua::Error::RuntimeError(format!(
                                    "AssetService:ComposeDecalAsync Unexpected key '{other}'"
                                )));
                            }
                        }
                    }
                    if has_map {
                        layer_count += 1;
                    }
                }
                if layer_count == 0 {
                    return Err(mlua::Error::RuntimeError(
                        "AssetService:ComposeDecalAsync layer stack does not contain any textures."
                            .to_owned(),
                    ));
                }
                // A composed decal stores a texture pack created through the
                // asset service; an offline client has no creator identity.
                Err(mlua::Error::RuntimeError(
                    "AssetService:ComposeDecalAsync cannot determine a user id for asset creation."
                        .to_owned(),
                ))
            },
        )?
    };
    let composed_layers = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (this, decal): (AnyUserData, Value)| {
            asset_service(&this, "GetComposedDecalLayers")?;
            let _ = content_argument(lua, &host, &decal, "GetComposedDecalLayers").ok();
            Err::<Value, _>(not_enabled("GetComposedDecalLayers"))
        })?
    };
    let create_texture =
        lua.create_function(move |_, (this, _content): (AnyUserData, Value)| {
            asset_service(&this, "CreateTextureAsync")?;
            Err::<Value, _>(not_enabled("CreateTextureAsync"))
        })?;

    // Remote and Studio-only members. Their argument checks run where the
    // reference performs them before contacting the service.
    let create_asset = {
        lua.create_function(
            move |_, (this, _object, _asset_type, _parameters): (
                AnyUserData,
                Value,
                Value,
                Option<Table>,
            )| {
                asset_service(&this, "CreateAssetAsync")?;
                Err::<Value, _>(mlua::Error::RuntimeError(
                    "CreateAssetAsync and CreateAssetVersionAsync can only be used in Studio or Open Cloud Luau execution tasks"
                        .to_owned(),
                ))
            },
        )?
    };
    let create_asset_version = {
        lua.create_function(
            move |_, (this, _object, _asset_type, _asset_id, _parameters): (
                AnyUserData,
                Value,
                Value,
                i64,
                Option<Table>,
            )| {
                asset_service(&this, "CreateAssetVersionAsync")?;
                Err::<Value, _>(mlua::Error::RuntimeError(
                    "CreateAssetAsync and CreateAssetVersionAsync can only be used in Studio or Open Cloud Luau execution tasks"
                        .to_owned(),
                ))
            },
        )?
    };
    let create_place = {
        let host = Rc::clone(host);
        lua.create_function(
            move |_, (this, name, template, _description): (
                AnyUserData,
                String,
                i64,
                String,
            )| {
                asset_service(&this, "CreatePlaceAsync")?;
                if is_client(&host) {
                    return Err(mlua::Error::RuntimeError(
                        "CreatePlaceAsync can only be called from a server script, aborting create function"
                            .to_owned(),
                    ));
                }
                if name.is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "CreatePlaceAsync placeName argument is empty!".to_owned(),
                    ));
                }
                if template <= 0 {
                    return Err(mlua::Error::RuntimeError(
                        "CreatePlaceAsync templatePlaceId <= 0, should be a positive value"
                            .to_owned(),
                    ));
                }
                Err::<i64, _>(remote("CreatePlaceAsync", "place creation service"))
            },
        )?
    };
    let create_place_in_inventory = {
        let host = Rc::clone(host);
        lua.create_function(
            move |_, (this, player, name, template, _description): (
                AnyUserData,
                Value,
                String,
                i64,
                String,
            )| {
                asset_service(&this, "CreatePlaceInPlayerInventoryAsync")?;
                let Value::UserData(userdata) = &player else {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #1 to 'CreatePlaceInPlayerInventoryAsync' (Instance expected)"
                            .to_owned(),
                    ));
                };
                let player = userdata
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(
                            "invalid argument #1 to 'CreatePlaceInPlayerInventoryAsync' (Instance expected)"
                                .to_owned(),
                        )
                    })?
                    .instance
                    .class_name();
                if player != "Player" {
                    return Err(mlua::Error::RuntimeError(
                        "CreatePlaceInPlayerInventoryAsync expects a Player".to_owned(),
                    ));
                }
                if name.is_empty() {
                    return Err(mlua::Error::RuntimeError(
                        "CreatePlaceInPlayerInventoryAsync placeName argument is empty!"
                            .to_owned(),
                    ));
                }
                if template <= 0 {
                    return Err(mlua::Error::RuntimeError(
                        "CreatePlaceInPlayerInventoryAsync templatePlaceId <= 0, should be a positive value"
                            .to_owned(),
                    ));
                }
                let _ = &host;
                Err::<i64, _>(remote(
                    "CreatePlaceInPlayerInventoryAsync",
                    "place creation service",
                ))
            },
        )?
    };
    let save_place = lua.create_function(
        move |_, (this, _parameters): (AnyUserData, Option<Table>)| {
            asset_service(&this, "SavePlaceAsync")?;
            Err::<(), _>(remote("SavePlaceAsync", "place saving service"))
        },
    )?;
    let load_asset = {
        let host = Rc::clone(host);
        lua.create_function(move |_, (this, _asset_id): (AnyUserData, i64)| {
            asset_service(&this, "LoadAssetAsync")?;
            if is_client(&host) {
                return Err(mlua::Error::RuntimeError(
                    "LoadAssetAsync cannot be used to load assets from the client".to_owned(),
                ));
            }
            Err::<Value, _>(remote("LoadAssetAsync", "asset delivery service"))
        })?
    };
    let data_model_content = lua.create_function(
        move |_, (this, _content, _options): (AnyUserData, Value, Option<Table>)| {
            asset_service(&this, "CreateDataModelContentAsync")?;
            Err::<Value, _>(mlua::Error::RuntimeError(
                "The input content type is not supported by AssetService::CreateDataModelContentAsync yet!"
                    .to_owned(),
            ))
        },
    )?;
    let game_places = lua.create_function(move |_, this: AnyUserData| {
        asset_service(&this, "GetGamePlacesAsync")?;
        Err::<Value, _>(remote("GetGamePlacesAsync", "place list service"))
    })?;
    let package_assets = lua.create_function(move |_, (this, _package): (AnyUserData, i64)| {
        asset_service(&this, "GetAssetIdsForPackageAsync")?;
        Err::<Value, _>(remote(
            "GetAssetIdsForPackageAsync",
            "asset delivery service",
        ))
    })?;
    let bundle_details = lua.create_function(move |_, (this, _bundle): (AnyUserData, i64)| {
        asset_service(&this, "GetBundleDetailsAsync")?;
        Err::<Value, _>(remote("GetBundleDetailsAsync", "catalog service"))
    })?;
    let audio_metadata = lua.create_function(move |_, (this, _ids): (AnyUserData, Table)| {
        asset_service(&this, "GetAudioMetadataAsync")?;
        Err::<Value, _>(remote("GetAudioMetadataAsync", "audio metadata service"))
    })?;
    let creator_asset = lua.create_function(move |_, (this, _creation): (AnyUserData, i64)| {
        asset_service(&this, "GetCreatorAssetID")?;
        Err::<i64, _>(remote("GetCreatorAssetID", "product info service"))
    })?;
    let latest_version = lua.create_function(move |_, (this, _asset): (AnyUserData, Value)| {
        asset_service(&this, "GetLatestVersionUriAsync")?;
        Err::<Value, _>(remote("GetLatestVersionUriAsync", "asset version service"))
    })?;
    let search_audio = lua.create_function(move |_, (this, _params): (AnyUserData, Value)| {
        asset_service(&this, "SearchAudioAsync")?;
        Err::<Value, _>(remote("SearchAudioAsync", "audio search service"))
    })?;
    let prompt_create_content = {
        let host = Rc::clone(host);
        lua.create_function(
            move |_, (this, _player, object, asset_type): (AnyUserData, Value, Value, Value)| {
                asset_service(&this, "PromptCreatePlatformContentAsync")?;
                if is_client(&host) {
                    return Err(mlua::Error::RuntimeError(
                        "AssetService::PromptCreatePlatformContentAsync can only be called from a server script."
                            .to_owned(),
                    ));
                }
                let kind = enum_argument(
                    &asset_type,
                    "AssetType",
                    "PromptCreatePlatformContentAsync",
                )?;
                // AssetType.Model = 10, AssetType.Image = 13 in the pinned
                // enumeration; every other type is rejected by the engine.
                if kind == 10 {
                    let Value::UserData(userdata) = &object else {
                        return Err(mlua::Error::RuntimeError(
                            "AssetService::PromptCreatePlatformContentAsync Model asset type requires a Model instance."
                                .to_owned(),
                        ));
                    };
                    let class = userdata
                        .borrow::<InstanceData>()
                        .map_err(|_| {
                            mlua::Error::RuntimeError(
                                "AssetService::PromptCreatePlatformContentAsync Model asset type requires a Model instance."
                                    .to_owned(),
                            )
                        })?
                        .instance
                        .class_name();
                    if class != "Model" {
                        return Err(mlua::Error::RuntimeError(
                            "AssetService::PromptCreatePlatformContentAsync Model asset type requires a Model instance."
                                .to_owned(),
                        ));
                    }
                } else if kind != 13 {
                    return Err(mlua::Error::RuntimeError(format!(
                        "AssetService::PromptCreatePlatformContentAsync AssetType '{kind}' is not supported."
                    )));
                }
                Err::<Value, _>(remote(
                    "PromptCreatePlatformContentAsync",
                    "asset creation prompt",
                ))
            },
        )?
    };
    let prompt_animation = lua.create_function(
        move |_, (this, _player, _callback): (AnyUserData, Value, Function)| {
            asset_service(&this, "PromptImportAnimationClipFromVideoAsync")?;
            Err::<Value, _>(mlua::Error::RuntimeError(
                "AssetService::PromptImportAnimationClipFromVideoAsync feature not enabled."
                    .to_owned(),
            ))
        },
    )?;

    methods.push(("ComposeDecalAsync", compose_decal));
    methods.push(("CreateDecalAsync", create_decal));
    methods.push(("CreateEditableImage", create_editable_image));
    methods.push(("CreateEditableImageAsync", create_editable_image_async));
    methods.push(("CreateEditableMesh", create_editable_mesh));
    methods.push(("CreateEditableMeshAsync", create_editable_mesh_async));
    methods.push(("CreateMeshPartAsync", create_mesh_part));
    methods.push(("CreateSurfaceAppearanceAsync", create_surface_appearance));
    methods.push(("CreateTextureAsync", create_texture));
    methods.push(("CreateAssetAsync", create_asset));
    methods.push(("CreateAssetVersionAsync", create_asset_version));
    methods.push(("CreatePlaceAsync", create_place));
    methods.push((
        "CreatePlaceInPlayerInventoryAsync",
        create_place_in_inventory,
    ));
    methods.push(("CreateDataModelContentAsync", data_model_content));
    methods.push(("SavePlaceAsync", save_place));
    methods.push(("LoadAssetAsync", load_asset));
    methods.push(("GetGamePlacesAsync", game_places));
    methods.push(("GetAssetIdsForPackage", package_assets.clone()));
    methods.push(("GetAssetIdsForPackageAsync", package_assets));
    methods.push(("GetBundleDetailsAsync", bundle_details));
    methods.push(("GetAudioMetadataAsync", audio_metadata));
    methods.push(("GetCreatorAssetID", creator_asset));
    methods.push(("GetLatestVersionUriAsync", latest_version));
    methods.push(("SearchAudio", search_audio.clone()));
    methods.push(("SearchAudioAsync", search_audio));
    methods.push(("GetComposedDecalLayers", composed_layers));
    methods.push(("PromptCreatePlatformContentAsync", prompt_create_content));
    methods.push(("PromptImportAnimationClipFromVideoAsync", prompt_animation));

    let mut state = host.borrow_mut();
    for (name, function) in methods {
        state
            .functions
            .service_methods
            .insert(("AssetService".to_owned(), name.to_owned()), function);
    }
    Ok(())
}
