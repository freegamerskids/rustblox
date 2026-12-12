//! `ContentProvider` and `InsertService` over an installed content service.
//!
//! The host owns no decoder and no file store. The integration layer installs
//! a [`ContentService`] with [`crate::ScriptContext::set_content_service`]; the
//! host then:
//!
//! - exposes `ContentProvider:PreloadAsync`, `Preload`,
//!   `GetAssetFetchStatus`, `GetAssetFetchStatusChangedSignal` and
//!   `RequestQueueSize`;
//! - exposes `InsertService:LoadAsset`, `loadAsset` and the unsupported-version
//!   errors;
//! - collects the content references `PreloadAsync` visits, using the class
//!   and alias rules of `docs/spec/assets.md`;
//! - parks a yielding call until the content phase makes every snapshot key
//!   terminal, runs the callbacks in collection order and then resumes the
//!   thread in the same frame;
//! - fires `AssetFetchFailed` and the per-key status signal from the content
//!   phase events.
//!
//! The decode, hash verification and status map belong to the service.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Table, Value};
use rbx_dom::{Dom, Instance};
use rbx_variant::{Content, Variant};

use crate::error::{OutputKind, OutputRecord, ScriptError};
use crate::host::{self, HostState};
use crate::instance_api::{self, InstanceData};
use crate::signal_api;
use crate::{enum_api, metadata::ScriptMetadata};

/// The decoded value kind a request expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentKind {
    /// Width, height and RGBA8 pixels.
    Image,
    /// Indexed triangle geometry.
    Mesh,
    /// Interleaved `f32` PCM.
    Audio,
    /// A keyframe animation container.
    Animation,
    /// A model container.
    Model,
}

/// The status values of `Enum.AssetFetchStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ContentStatus {
    /// The artifact decoded successfully.
    Success,
    /// The request failed.
    Failure,
    /// No consumer has requested the key.
    #[default]
    None,
    /// A request is queued or decoding.
    Loading,
    /// Present for enum completeness; the local store never produces it.
    TimedOut,
}

impl ContentStatus {
    /// The numeric `AssetFetchStatus` value.
    pub fn as_u8(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::Failure => 1,
            Self::None => 2,
            Self::Loading => 3,
            Self::TimedOut => 4,
        }
    }
}

/// One content-phase event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentEvent {
    /// A key changed status.
    StatusChanged {
        /// The canonical key.
        key: String,
        /// The new status.
        status: ContentStatus,
    },
    /// A key moved from `Loading` to `Failure`.
    Failed {
        /// The canonical key.
        key: String,
        /// The failure category and detail.
        detail: String,
    },
}

/// The content backend installed by the integration layer.
///
/// Every method may mutate the backend's own status map or decoded cache. The
/// host calls [`ContentService::step`] once per content phase and applies the
/// returned events in order.
pub trait ContentService {
    /// Requests `content` with an expected kind.
    ///
    /// Returns the canonical key, or `None` for an empty reference. A status
    /// of `Loading` or `Success` is a no-op; a `Failure` is retried.
    fn request(&mut self, content: &str, kind: ContentKind) -> Option<String>;

    /// The status of a content string.
    fn status(&mut self, content: &str) -> ContentStatus;

    /// The canonical key of a content string, or `None` when it is empty.
    fn canonical_key(&mut self, content: &str) -> Option<String>;

    /// The status of an already canonical key.
    fn key_status(&mut self, key: &str) -> ContentStatus;

    /// `ContentProvider.RequestQueueSize`.
    fn request_queue_size(&self) -> usize;

    /// Runs one content phase and returns its events in application order.
    fn step(&mut self) -> Vec<ContentEvent>;

    /// Runs one content phase that must reach a terminal state.
    ///
    /// It is used while a `PreloadAsync` or `InsertService:LoadAsset` caller
    /// is parked: those calls must observe their snapshot's terminal status
    /// when the content phase ends. Hosts that decode on a worker override
    /// this to decode synchronously for the phase. The default delegates to
    /// [`ContentService::step`].
    fn step_blocking(&mut self) -> Vec<ContentEvent> {
        self.step()
    }

    /// The recorded failure detail for a key, when its status is `Failure`.
    fn failure(&mut self, key: &str) -> Option<String>;

    /// The decoded image dimensions of a successfully loaded key.
    fn image_size(&mut self, key: &str) -> Option<(u32, u32)>;

    /// Builds the `InsertService` result for a model id.
    ///
    /// The returned instance must be detached and belong to `dom`.
    fn load_model(&mut self, id: i64, dom: &Dom) -> Result<Instance, String>;
}

/// A parked `PreloadAsync` or `InsertService:LoadAsset` call.
pub(crate) enum ContentWait {
    /// A yielding `PreloadAsync` snapshot.
    Preload {
        /// The calling thread.
        thread: u64,
        /// The snapshot keys in collection order.
        keys: Vec<String>,
        /// The optional per-key callback.
        callback: Option<Function>,
    },
    /// A yielding `LoadAsset` request.
    LoadAsset {
        /// The calling thread.
        thread: u64,
        /// The positive asset id.
        id: i64,
    },
}

const PRELOAD_WRAPPER: &str = r#"
return function(begin_preload, begin_asset, wait)
    local methods = {}
    methods.PreloadAsync = function(self, list, callback)
        local ready = begin_preload(self, list, callback)
        if ready then
            return nil
        end
        wait()
        return nil
    end
    methods.LoadAsset = function(self, id)
        local instance = begin_asset(self, id)
        if instance ~= nil then
            return instance
        end
        local value, err = wait()
        if err ~= nil then
            error(err, 0)
        end
        return value
    end
    return methods
end
"#;

/// Installs the content methods and the prebuilt status helpers.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let wait = host
        .borrow()
        .functions
        .content_wait
        .clone()
        .ok_or_else(|| ScriptError::Lua("the content wait helper is missing".to_owned()))?;
    let begin_preload_host = Rc::clone(host);
    let begin_preload = lua.create_function(move |lua, args: (AnyUserData, Value, Value)| {
        begin_preload(lua, &begin_preload_host, args)
    })?;
    let begin_asset_host = Rc::clone(host);
    let begin_asset = lua.create_function(move |lua, args: (AnyUserData, Value)| {
        begin_asset(lua, &begin_asset_host, args)
    })?;
    let factory: Function = lua.load(PRELOAD_WRAPPER).eval()?;
    let methods: Table = factory.call((begin_preload, begin_asset, wait))?;
    let preload_async: Function = methods.get("PreloadAsync")?;
    let load_asset: Function = methods.get("LoadAsset")?;

    let preload_host = Rc::clone(host);
    let preload = lua.create_function(move |lua, (this, value): (AnyUserData, Value)| {
        deprecated_preload(lua, &preload_host, &this, value)
    })?;
    let status_host = Rc::clone(host);
    let status = lua.create_function(move |lua, (this, value): (AnyUserData, Value)| {
        fetch_status(lua, &status_host, &this, value)
    })?;
    let signal_host = Rc::clone(host);
    let signal = lua.create_function(move |lua, (this, value): (AnyUserData, Value)| {
        fetch_status_signal(lua, &signal_host, &this, value)
    })?;
    let version_host = Rc::clone(host);
    let version = lua.create_function(move |_, ()| {
        let _ = &version_host;
        Err::<Value, _>(mlua::Error::RuntimeError(
            "InsertService: asset versions are not supported".to_owned(),
        ))
    })?;
    let latest_host = Rc::clone(host);
    let latest = lua.create_function(move |_, ()| {
        let _ = &latest_host;
        Err::<Value, _>(mlua::Error::RuntimeError(
            "InsertService: asset versions are not supported".to_owned(),
        ))
    })?;

    let mut state = host.borrow_mut();
    let functions = &mut state.functions;
    functions.content_methods.insert(
        ("ContentProvider".to_owned(), "PreloadAsync".to_owned()),
        preload_async,
    );
    functions.content_methods.insert(
        ("ContentProvider".to_owned(), "Preload".to_owned()),
        preload,
    );
    functions.content_methods.insert(
        (
            "ContentProvider".to_owned(),
            "GetAssetFetchStatus".to_owned(),
        ),
        status,
    );
    functions.content_methods.insert(
        (
            "ContentProvider".to_owned(),
            "GetAssetFetchStatusChangedSignal".to_owned(),
        ),
        signal,
    );
    functions.content_methods.insert(
        ("InsertService".to_owned(), "LoadAsset".to_owned()),
        load_asset.clone(),
    );
    functions.content_methods.insert(
        ("InsertService".to_owned(), "loadAsset".to_owned()),
        load_asset,
    );
    functions.content_methods.insert(
        ("InsertService".to_owned(), "LoadAssetVersion".to_owned()),
        version,
    );
    functions.content_methods.insert(
        (
            "InsertService".to_owned(),
            "GetLatestAssetVersionAsync".to_owned(),
        ),
        latest,
    );

    // Encryption-key registration. The keys are engine-side state: a fetch
    // consults the per-asset key first and the default key second. The host
    // records them for `ListEncryptedAssets`; decrypting a downloaded artifact
    // is the content host's job.
    let register_asset = {
        let host = Rc::clone(host);
        lua.create_function(
            move |_, (this, asset_id, encryption_key): (AnyUserData, Value, String)| {
                content_provider(&this, "RegisterEncryptedAsset")?;
                let asset_id = asset_id_argument(&asset_id, "RegisterEncryptedAsset")?;
                host.borrow_mut()
                    .content_asset_keys
                    .insert(asset_id, encryption_key);
                Ok(())
            },
        )?
    };
    let unregister_asset = {
        let host = Rc::clone(host);
        lua.create_function(move |_, (this, asset_id): (AnyUserData, Value)| {
            content_provider(&this, "UnregisterEncryptedAsset")?;
            let asset_id = asset_id_argument(&asset_id, "UnregisterEncryptedAsset")?;
            host.borrow_mut().content_asset_keys.remove(&asset_id);
            Ok(())
        })?
    };
    let register_default = {
        let host = Rc::clone(host);
        lua.create_function(move |_, (this, encryption_key): (AnyUserData, String)| {
            content_provider(&this, "RegisterDefaultEncryptionKey")?;
            host.borrow_mut().content_default_key = Some(encryption_key);
            Ok(())
        })?
    };
    let unregister_default = {
        let host = Rc::clone(host);
        lua.create_function(move |_, this: AnyUserData| {
            content_provider(&this, "UnregisterDefaultEncryptionKey")?;
            host.borrow_mut().content_default_key = None;
            Ok(())
        })?
    };
    let register_session_asset = {
        lua.create_function(
            move |_, (this, asset_id, _session_key): (AnyUserData, Value, String)| {
                content_provider(&this, "RegisterSessionEncryptedAsset")?;
                let _ = asset_id_argument(&asset_id, "RegisterSessionEncryptedAsset")?;
                Err::<(), _>(mlua::Error::RuntimeError(
                    "ContentProvider:RegisterSessionEncryptedAsset requires a session encryption context"
                        .to_owned(),
                ))
            },
        )?
    };
    let register_default_session = lua.create_function(
        move |_, (this, _session_key): (AnyUserData, String)| {
            content_provider(&this, "RegisterDefaultSessionKey")?;
            Err::<(), _>(mlua::Error::RuntimeError(
                "ContentProvider:RegisterDefaultSessionKey requires a session encryption context"
                    .to_owned(),
            ))
        },
    )?;
    let list_encrypted = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, this: AnyUserData| {
            content_provider(&this, "ListEncryptedAssets")?;
            let table = lua.create_table()?;
            let ids: Vec<i64> = host.borrow().content_asset_keys.keys().copied().collect();
            for (index, id) in ids.into_iter().enumerate() {
                table.raw_set(index + 1, id)?;
            }
            Ok(table)
        })?
    };
    functions.content_methods.insert(
        (
            "ContentProvider".to_owned(),
            "RegisterEncryptedAsset".to_owned(),
        ),
        register_asset,
    );
    functions.content_methods.insert(
        (
            "ContentProvider".to_owned(),
            "UnregisterEncryptedAsset".to_owned(),
        ),
        unregister_asset,
    );
    functions.content_methods.insert(
        (
            "ContentProvider".to_owned(),
            "RegisterDefaultEncryptionKey".to_owned(),
        ),
        register_default,
    );
    functions.content_methods.insert(
        (
            "ContentProvider".to_owned(),
            "UnregisterDefaultEncryptionKey".to_owned(),
        ),
        unregister_default,
    );
    functions.content_methods.insert(
        (
            "ContentProvider".to_owned(),
            "RegisterSessionEncryptedAsset".to_owned(),
        ),
        register_session_asset,
    );
    functions.content_methods.insert(
        (
            "ContentProvider".to_owned(),
            "RegisterDefaultSessionKey".to_owned(),
        ),
        register_default_session,
    );
    functions.content_methods.insert(
        (
            "ContentProvider".to_owned(),
            "ListEncryptedAssets".to_owned(),
        ),
        list_encrypted,
    );
    Ok(())
}

/// Requires a `ContentProvider` receiver.
fn content_provider(this: &AnyUserData, member: &str) -> mlua::Result<()> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects a ContentProvider")))?;
    if data.instance.class_name() != "ContentProvider" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a ContentProvider method"
        )));
    }
    Ok(())
}

/// Reads an asset id argument: an integer or an `rbxassetid://` string.
fn asset_id_argument(value: &Value, member: &str) -> mlua::Result<i64> {
    let invalid = || {
        mlua::Error::RuntimeError(format!(
            "ContentProvider:{member} expects valid ContentId"
        ))
    };
    let id = match value {
        Value::Integer(id) => *id,
        Value::Number(id) if id.is_finite() && id.fract() == 0.0 => *id as i64,
        Value::String(text) => {
            let text = text.to_str()?.to_string();
            let digits = text
                .strip_prefix("rbxassetid://")
                .unwrap_or(text.as_str());
            digits.parse::<i64>().map_err(|_| invalid())?
        }
        _ => return Err(invalid()),
    };
    if id <= 0 {
        return Err(invalid());
    }
    Ok(id)
}

/// Returns the Luau function for a content method of `key` on `instance`.
pub(crate) fn member_function(
    _lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    let function = {
        let state = host.borrow();
        let functions = &state.functions;
        functions
            .content_methods
            .get(&(class.to_owned(), key.to_owned()))?
            .clone()
    };
    Some(function)
}

/// Requests a key only when it has no status record yet.
fn request_if_never_requested(
    service: &Rc<RefCell<dyn ContentService>>,
    asset: &str,
    kind: ContentKind,
) {
    let mut service = service.borrow_mut();
    let Some(key) = service.canonical_key(asset) else {
        return;
    };
    if service.key_status(&key) == ContentStatus::None {
        service.request(asset, kind);
    }
}

/// Whether a member name is a host-computed content property of `class`.
fn content_property(class: &str, key: &str) -> bool {
    matches!(
        (class, key),
        ("ContentProvider", "RequestQueueSize")
            | (
                "ImageLabel" | "ImageButton",
                "IsLoaded" | "ContentImageSize"
            )
            | ("ImageButton", "HoverImage" | "PressedImage")
    )
}

/// Reads a host-computed content property.
pub(crate) fn property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let class = instance.class_name();
    if !content_property(class, key) {
        return Ok(None);
    }
    let Some(service) = content_service(host) else {
        return Ok(None);
    };
    match (class, key) {
        ("ContentProvider", "RequestQueueSize") => Ok(Some(Value::Integer(
            service.borrow().request_queue_size() as i64,
        ))),
        ("ImageLabel" | "ImageButton", "IsLoaded") => {
            let Some(asset) = effective_ref(instance, &["ImageContent", "Image"]) else {
                return Ok(Some(Value::Boolean(false)));
            };
            let mut service = service.borrow_mut();
            let Some(key) = service.canonical_key(&asset) else {
                return Ok(Some(Value::Boolean(false)));
            };
            Ok(Some(Value::Boolean(
                service.key_status(&key) == ContentStatus::Success,
            )))
        }
        ("ImageLabel" | "ImageButton", "ContentImageSize") => {
            let Some(asset) = effective_ref(instance, &["ImageContent", "Image"]) else {
                return Ok(Some(Value::UserData(vector2_value(lua, 0.0, 0.0)?)));
            };
            let mut service = service.borrow_mut();
            let Some(key) = service.canonical_key(&asset) else {
                return Ok(Some(Value::UserData(vector2_value(lua, 0.0, 0.0)?)));
            };
            let (width, height) = service.image_size(&key).unwrap_or((0, 0));
            Ok(Some(Value::UserData(vector2_value(
                lua,
                width as f32,
                height as f32,
            )?)))
        }
        ("ImageButton", "HoverImage" | "PressedImage") => Ok(None),
        _ => Ok(None),
    }
}

/// Applies a content-owned property write.
///
/// Image assignments start or retry the request immediately, so the content
/// phase of the next frame applies the terminal status. `IsLoaded` and
/// `ContentImageSize` are read-only and silently ignored.
pub(crate) fn write_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    let class = instance.class_name();
    if name == "Parent"
        && let Value::UserData(parent) = value
        && let Ok(parent) = parent.borrow::<InstanceData>()
    {
        let parent_instance = &parent.instance;
        let root = host.borrow().data_model.clone();
        if (parent_instance.is_descendant_of(&root)
            || parent_instance.referent() == root.referent())
            && let Some(service) = content_service(host)
        {
            let metadata = host.borrow().metadata.clone();
            let mut collected = Vec::new();
            collect_keys(&metadata, instance, &mut collected);
            for (asset, kind) in collected {
                request_if_never_requested(&service, &asset, kind);
            }
        }
    }
    match (class, name) {
        ("ImageLabel" | "ImageButton", "IsLoaded" | "ContentImageSize") => Ok(true),
        ("Sound", "SoundId" | "AudioContent") | ("AudioPlayer", "Asset" | "AudioContent") => {
            let Some(content) = content_string(lua, host, value) else {
                return Ok(false);
            };
            if content.is_empty() || !in_data_model(host, instance) {
                return Ok(false);
            }
            if class == "AudioPlayer"
                && !matches!(instance.get_property("AutoLoad"), Some(Variant::Bool(true)))
            {
                return Ok(false);
            }
            if let Some(service) = content_service(host) {
                service.borrow_mut().request(&content, ContentKind::Audio);
            }
            Ok(false)
        }
        (
            "Decal" | "Texture",
            "ColorMapContent"
            | "TextureContent"
            | "ColorMap"
            | "Texture"
            | "NormalMapContent"
            | "NormalMap"
            | "RoughnessMapContent"
            | "RoughnessMap"
            | "MetalnessMapContent"
            | "MetalnessMap"
            | "EmissiveMaskContent",
        )
        | ("SpecialMesh", "MeshContent" | "MeshId" | "TextureContent" | "TextureId")
        | ("MeshPart", "TextureContent" | "TextureID" | "MeshContent" | "MeshId") => {
            let Some(content) = content_string(lua, host, value) else {
                return Ok(false);
            };
            if content.is_empty() || !in_data_model(host, instance) {
                return Ok(false);
            }
            let kind = if name.contains("Mesh") {
                ContentKind::Mesh
            } else {
                ContentKind::Image
            };
            if let Some(service) = content_service(host) {
                service.borrow_mut().request(&content, kind);
            }
            Ok(false)
        }
        ("ImageLabel" | "ImageButton", "Image" | "ImageContent") => {
            let Some(content) = content_string(lua, host, value) else {
                return Ok(false);
            };
            if content.is_empty() || !in_data_model(host, instance) {
                return Ok(false);
            }
            if effective_ref(instance, &["ImageContent", "Image"]).as_deref()
                == Some(content.as_str())
            {
                // Assigning the same reference is a no-op, including its size.
                return Ok(false);
            }
            let value = if let Some(service) = content_service(host) {
                let mut service = service.borrow_mut();
                let key = service.request(&content, ContentKind::Image);
                let size = key.as_deref().and_then(|key| {
                    (service.key_status(key) == ContentStatus::Success)
                        .then(|| service.image_size(key))
                        .flatten()
                });
                size.map_or(Variant::Vector2(rbx_math::Vector2::ZERO), |(w, h)| {
                    Variant::Vector2(rbx_math::Vector2::new(w as f32, h as f32))
                })
            } else {
                Variant::Vector2(rbx_math::Vector2::ZERO)
            };
            let dom = host.borrow().dom.clone();
            let _ =
                dom.without_event_observer(|| instance.load_property("ContentImageSize", value));
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn vector2_value(lua: &Lua, x: f32, y: f32) -> mlua::Result<AnyUserData> {
    let vector2: Table = lua.globals().get("Vector2")?;
    let constructor: Function = vector2.get("new")?;
    constructor.call((x, y))
}

fn content_service(host: &Rc<RefCell<HostState>>) -> Option<Rc<RefCell<dyn ContentService>>> {
    host.borrow().content.clone()
}

/// Whether automatic property-driven requests apply to `instance` yet.
fn in_data_model(host: &Rc<RefCell<HostState>>, instance: &Instance) -> bool {
    let root = host.borrow().data_model.clone();
    instance.is_descendant_of(&root)
}

fn current_thread(host: &Rc<RefCell<HostState>>) -> Result<u64, mlua::Error> {
    host.borrow()
        .current_thread()
        .ok_or_else(|| mlua::Error::RuntimeError("the content call is not on a thread".to_owned()))
}

/// Converts a content string out of a `string`, `ContentId` or `Content` value.
fn content_string(lua: &Lua, host: &Rc<RefCell<HostState>>, value: &Value) -> Option<String> {
    let variant = crate::convert::lua_to_variant(lua, host, value, None).ok()?;
    match variant {
        Variant::String(text) => Some(text),
        Variant::ContentId(content) => Some(content.0),
        Variant::Content(Content::Uri(uri)) => Some(uri),
        Variant::Content(Content::None | Content::Object(_)) => None,
        _ => None,
    }
}

/// The first non-empty alias of `instance`, using the `Content` precedence.
fn effective_ref(instance: &Instance, properties: &[&str]) -> Option<String> {
    for property in properties {
        let Some(value) = instance.get_property(property) else {
            continue;
        };
        match value {
            Variant::Content(Content::None) => continue,
            Variant::Content(Content::Object(_)) => return None,
            Variant::Content(Content::Uri(uri)) if uri.is_empty() => continue,
            Variant::Content(Content::Uri(uri)) => return Some(uri),
            Variant::ContentId(content) if content.0.is_empty() => continue,
            Variant::ContentId(content) => return Some(content.0),
            Variant::String(text) if text.is_empty() => continue,
            Variant::String(text) => return Some(text),
            _ => continue,
        }
    }
    None
}

fn is_a(metadata: &Rc<dyn ScriptMetadata>, class: &str, base: &str) -> bool {
    class == base || metadata.inherits(class, base)
}

fn has_keyframe_child(instance: &Instance) -> bool {
    instance
        .children()
        .iter()
        .any(|child| child.class_name() == "KeyframeSequence")
}

/// Collects the `PreloadAsync` keys of one instance and its descendants.
fn collect_keys(
    metadata: &Rc<dyn ScriptMetadata>,
    instance: &Instance,
    out: &mut Vec<(String, ContentKind)>,
) {
    let class = instance.class_name();
    if class == "SurfaceAppearance" {
        return;
    }
    let mut push = |asset: Option<String>, kind: ContentKind| {
        if let Some(asset) = asset
            && !asset.is_empty()
            && !out.iter().any(|(seen, _)| seen == &asset)
        {
            out.push((asset, kind));
        }
    };
    if is_a(metadata, class, "Decal") {
        push(
            effective_ref(
                instance,
                &["ColorMapContent", "TextureContent", "ColorMap", "Texture"],
            ),
            ContentKind::Image,
        );
        push(
            effective_ref(instance, &["NormalMapContent", "NormalMap"]),
            ContentKind::Image,
        );
        push(
            effective_ref(instance, &["RoughnessMapContent", "RoughnessMap"]),
            ContentKind::Image,
        );
        push(
            effective_ref(instance, &["MetalnessMapContent", "MetalnessMap"]),
            ContentKind::Image,
        );
        push(
            effective_ref(instance, &["EmissiveMaskContent"]),
            ContentKind::Image,
        );
    } else if class == "MeshPart" {
        push(
            effective_ref(instance, &["MeshContent", "MeshId"]),
            ContentKind::Mesh,
        );
        push(
            effective_ref(instance, &["TextureContent", "TextureID"]),
            ContentKind::Image,
        );
    } else if class == "SpecialMesh" {
        push(
            effective_ref(instance, &["MeshContent", "MeshId"]),
            ContentKind::Mesh,
        );
        push(
            effective_ref(instance, &["TextureContent", "TextureId"]),
            ContentKind::Image,
        );
    } else if class == "Sound" {
        push(
            effective_ref(instance, &["AudioContent", "SoundId"]),
            ContentKind::Audio,
        );
    } else if class == "AudioPlayer" {
        push(
            effective_ref(instance, &["AudioContent", "Asset"]),
            ContentKind::Audio,
        );
    } else if class == "ImageLabel" || class == "ImageButton" {
        push(
            effective_ref(instance, &["ImageContent", "Image"]),
            ContentKind::Image,
        );
        if class == "ImageButton" {
            push(effective_ref(instance, &["HoverImage"]), ContentKind::Image);
            push(
                effective_ref(instance, &["PressedImage"]),
                ContentKind::Image,
            );
        }
    } else if class == "Animation" {
        if !has_keyframe_child(instance) {
            push(
                effective_ref(instance, &["AnimationContent", "AnimationId"]),
                ContentKind::Animation,
            );
        }
    } else if class == "Beam" || class == "Trail" || class == "ParticleEmitter" {
        push(
            effective_ref(instance, &["TextureContent", "Texture"]),
            ContentKind::Image,
        );
    } else if class == "Sky" {
        for property in [
            "SkyboxBkContent",
            "SkyboxDnContent",
            "SkyboxFtContent",
            "SkyboxLfContent",
            "SkyboxRtContent",
            "SkyboxUpContent",
            "SkyboxBk",
            "SkyboxDn",
            "SkyboxFt",
            "SkyboxLf",
            "SkyboxRt",
            "SkyboxUp",
            "SunTextureContent",
            "SunTextureId",
            "MoonTextureContent",
            "MoonTextureId",
        ] {
            push(effective_ref(instance, &[property]), ContentKind::Image);
        }
    }
    for child in instance.children() {
        collect_keys(metadata, &child, out);
    }
}

fn expect_instance(value: &Value, member: &str) -> mlua::Result<Instance> {
    match value {
        Value::UserData(userdata) => match userdata.borrow::<InstanceData>() {
            Ok(data) => Ok(data.instance.clone()),
            Err(_) => Err(mlua::Error::RuntimeError(format!(
                "invalid argument to '{member}' (Instance expected)"
            ))),
        },
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Instance expected, got {})",
            other.type_name()
        ))),
    }
}

fn expect_callback(value: &Value) -> mlua::Result<Option<Function>> {
    match value {
        Value::Nil => Ok(None),
        Value::Function(function) => Ok(Some(function.clone())),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #2 to 'PreloadAsync' (function or nil expected, got {})",
            other.type_name()
        ))),
    }
}

fn enum_status(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    status: ContentStatus,
) -> mlua::Result<Value> {
    let items = host
        .borrow()
        .metadata
        .enum_items("AssetFetchStatus")
        .unwrap_or_default();
    if let Some((name, _)) = items
        .iter()
        .find(|(_, value)| *value == u32::from(status.as_u8()))
    {
        let item =
            enum_api::item_value(lua, host, "AssetFetchStatus", name).map_err(mlua::Error::from)?;
        Ok(Value::UserData(item))
    } else {
        Ok(Value::Integer(i64::from(status.as_u8())))
    }
}

fn run_callbacks(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    keys: &[String],
    callback: &Option<Function>,
) -> mlua::Result<()> {
    let Some(callback) = callback else {
        return Ok(());
    };
    let service = content_service(host);
    for key in keys {
        if let Some(service) = &service {
            let mut service = service.borrow_mut();
            let status = service.key_status(key);
            if status == ContentStatus::Failure {
                let detail = service
                    .failure(key)
                    .unwrap_or_else(|| "the asset could not be loaded".to_owned());
                host.borrow_mut().output.push(OutputRecord {
                    kind: OutputKind::Warn,
                    text: format!("{key}: {detail}"),
                });
            }
        }
        let status = service.as_ref().map_or(ContentStatus::Failure, |service| {
            service.borrow_mut().key_status(key)
        });
        let value = enum_status(lua, host, status)?;
        callback.call::<()>((key.as_str(), value))?;
    }
    Ok(())
}

fn begin_preload(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    (this, list, callback): (AnyUserData, Value, Value),
) -> mlua::Result<bool> {
    {
        let data = this.borrow::<InstanceData>()?;
        if data.instance.class_name() != "ContentProvider" {
            return Err(mlua::Error::RuntimeError(
                "PreloadAsync is not a valid member of this instance".to_owned(),
            ));
        }
    }
    let Value::Table(list) = list else {
        return Err(mlua::Error::RuntimeError(
            "invalid argument #1 to 'PreloadAsync' (table expected)".to_owned(),
        ));
    };
    let callback = expect_callback(&callback)?;
    let metadata = host.borrow().metadata.clone();
    let mut collected = Vec::new();
    for value in list.sequence_values::<Value>() {
        let value = value?;
        if let Value::String(text) = &value {
            // Roblox accepts a content string in the same list as instances;
            // the app shell preloads thumbnail references this way.
            let asset = text
                .to_str()
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                .to_string();
            collected.push((asset, ContentKind::Image));
            continue;
        }
        let instance = expect_instance(&value, "PreloadAsync")?;
        collect_keys(&metadata, &instance, &mut collected);
    }
    let Some(service) = content_service(host) else {
        run_callbacks(lua, host, &[], &callback)?;
        return Ok(true);
    };
    let mut keys = Vec::with_capacity(collected.len());
    let mut seen = HashSet::new();
    for (asset, kind) in collected {
        if let Some(key) = service.borrow_mut().request(&asset, kind)
            && seen.insert(key.clone())
        {
            keys.push(key);
        }
    }
    let all_success = {
        let mut service = service.borrow_mut();
        keys.iter()
            .all(|key| service.key_status(key) == ContentStatus::Success)
    };
    if all_success {
        run_callbacks(lua, host, &keys, &callback)?;
        return Ok(true);
    }
    let thread = current_thread(host)?;
    host.borrow_mut().content_waits.push(ContentWait::Preload {
        thread,
        keys,
        callback,
    });
    Ok(false)
}

fn parse_asset_id(value: &Value) -> Result<i64, String> {
    let id = match value {
        Value::Integer(id) => *id,
        Value::Number(number) if number.is_finite() && number.fract() == 0.0 => *number as i64,
        _ => {
            return Err(
                "invalid argument #1 to 'LoadAsset' (positive integer expected)".to_owned(),
            );
        }
    };
    if id <= 0 {
        return Err("invalid argument #1 to 'LoadAsset' (positive integer expected)".to_owned());
    }
    Ok(id)
}

fn begin_asset(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    (this, value): (AnyUserData, Value),
) -> mlua::Result<Value> {
    {
        let data = this.borrow::<InstanceData>()?;
        if data.instance.class_name() != "InsertService" {
            return Err(mlua::Error::RuntimeError(
                "LoadAsset is not a valid member of this instance".to_owned(),
            ));
        }
    }
    let id = parse_asset_id(&value).map_err(mlua::Error::RuntimeError)?;
    let Some(service) = content_service(host) else {
        return Err(mlua::Error::RuntimeError(format!(
            "InsertService: asset {id} could not be loaded"
        )));
    };
    let key = format!("rbxassetid://{id}");
    let status = {
        let mut service_ref = service.borrow_mut();
        service_ref.request(&key, ContentKind::Model);
        service_ref.key_status(&key)
    };
    if status == ContentStatus::Success {
        let dom = host.borrow().dom.clone();
        let instance = service
            .borrow_mut()
            .load_model(id, dom.as_ref())
            .map_err(mlua::Error::RuntimeError)?;
        let value =
            instance_api::instance_value(lua, host, &instance).map_err(mlua::Error::from)?;
        return Ok(Value::UserData(value));
    }
    let thread = current_thread(host)?;
    host.borrow_mut()
        .content_waits
        .push(ContentWait::LoadAsset { thread, id });
    Ok(Value::Nil)
}

fn deprecated_preload(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    value: Value,
) -> mlua::Result<()> {
    {
        let data = this.borrow::<InstanceData>()?;
        if data.instance.class_name() != "ContentProvider" {
            return Err(mlua::Error::RuntimeError(
                "Preload is not a valid member of this instance".to_owned(),
            ));
        }
    }
    let Some(asset) = content_string(lua, host, &value) else {
        return Ok(());
    };
    if asset.is_empty() {
        return Ok(());
    }
    if let Some(service) = content_service(host) {
        service.borrow_mut().request(&asset, ContentKind::Image);
    }
    Ok(())
}

fn fetch_status(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    value: Value,
) -> mlua::Result<Value> {
    {
        let data = this.borrow::<InstanceData>()?;
        if data.instance.class_name() != "ContentProvider" {
            return Err(mlua::Error::RuntimeError(
                "GetAssetFetchStatus is not a valid member of this instance".to_owned(),
            ));
        }
    }
    let status = match content_string(lua, host, &value) {
        Some(asset) if !asset.is_empty() => content_service(host)
            .map_or(ContentStatus::None, |service| {
                service.borrow_mut().status(&asset)
            }),
        _ => ContentStatus::None,
    };
    enum_status(lua, host, status)
}

fn fetch_status_signal(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    value: Value,
) -> mlua::Result<Value> {
    let provider = {
        let data = this.borrow::<InstanceData>()?;
        if data.instance.class_name() != "ContentProvider" {
            return Err(mlua::Error::RuntimeError(
                "GetAssetFetchStatusChangedSignal is not a valid member of this instance"
                    .to_owned(),
            ));
        }
        data.instance.referent()
    };
    let key = match content_string(lua, host, &value) {
        Some(asset) if !asset.is_empty() => content_service(host)
            .and_then(|service| service.borrow_mut().canonical_key(&asset))
            .unwrap_or(asset),
        _ => String::new(),
    };
    Ok(Value::UserData(
        signal_api::signal_value(
            lua,
            host,
            signal_api::HostSignal::Named {
                instance: provider,
                name: format!("AssetFetchStatusChanged:{key}"),
            },
        )
        .map_err(mlua::Error::from)?,
    ))
}

/// Runs the content phase: applies service events, then resumes waiting calls.
pub(crate) fn run_phase(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let blocking = !host.borrow().content_waits.is_empty();
    let events = match content_service(host) {
        Some(service) if blocking => service.borrow_mut().step_blocking(),
        Some(service) => service.borrow_mut().step(),
        None => Vec::new(),
    };
    if !events.is_empty() {
        let provider = host
            .borrow()
            .data_model
            .find_service("ContentProvider")
            .ok()
            .flatten()
            .map(|service| service.referent());
        for event in events {
            match event {
                ContentEvent::StatusChanged { key, status } => {
                    if let Some(provider) = provider {
                        let value = enum_status(lua, host, status)?;
                        signal_api::fire_named(
                            lua,
                            host,
                            provider,
                            &format!("AssetFetchStatusChanged:{key}"),
                            vec![value],
                        )?;
                    }
                }
                ContentEvent::Failed { key, detail } => {
                    if let Some(provider) = provider {
                        let value = lua.create_string(&key)?;
                        signal_api::fire_named(
                            lua,
                            host,
                            provider,
                            "AssetFetchFailed",
                            vec![Value::String(value)],
                        )?;
                    }
                    let _ = detail;
                }
            }
        }
    }
    resume_waits(lua, host)
}

fn resume_waits(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    loop {
        let service = host.borrow().content.clone();
        let Some(service) = service else {
            break;
        };
        let ready = {
            let mut service = service.borrow_mut();
            let mut ready = Vec::new();
            let waits = std::mem::take(&mut host.borrow_mut().content_waits);
            let mut keep = Vec::new();
            for wait in waits {
                match wait {
                    ContentWait::Preload {
                        thread,
                        keys,
                        callback,
                    } => {
                        if keys
                            .iter()
                            .all(|key| service.key_status(key) != ContentStatus::Loading)
                        {
                            ready.push(ReadyWait::Preload {
                                thread,
                                keys,
                                callback,
                            });
                        } else {
                            keep.push(ContentWait::Preload {
                                thread,
                                keys,
                                callback,
                            });
                        }
                    }
                    ContentWait::LoadAsset { thread, id } => {
                        let status = service.key_status(&format!("rbxassetid://{id}"));
                        if status != ContentStatus::Loading {
                            ready.push(ReadyWait::LoadAsset { thread, id, status });
                        } else {
                            keep.push(ContentWait::LoadAsset { thread, id });
                        }
                    }
                }
            }
            host.borrow_mut().content_waits = keep;
            ready
        };
        if ready.is_empty() {
            break;
        }
        for wait in ready {
            match wait {
                ReadyWait::Preload {
                    thread,
                    keys,
                    callback,
                } => {
                    if let Err(error) = run_callbacks(lua, host, &keys, &callback) {
                        host::resume_thread(
                            lua,
                            host,
                            thread,
                            MultiValue::new(),
                            Some(Value::String(lua.create_string(error.to_string())?)),
                        )?;
                    } else {
                        host::resume_thread(
                            lua,
                            host,
                            thread,
                            MultiValue::from_vec(vec![Value::Boolean(true)]),
                            None,
                        )?;
                    }
                }
                ReadyWait::LoadAsset { thread, id, status } => {
                    if status == ContentStatus::Success {
                        let dom = host.borrow().dom.clone();
                        let result = {
                            let service = content_service(host);
                            service.and_then(|service| {
                                service.borrow_mut().load_model(id, dom.as_ref()).ok()
                            })
                        };
                        match result {
                            Some(instance) => {
                                let value = instance_api::instance_value(lua, host, &instance)?;
                                host::resume_thread(
                                    lua,
                                    host,
                                    thread,
                                    MultiValue::from_vec(vec![Value::UserData(value)]),
                                    None,
                                )?;
                            }
                            None => {
                                let message =
                                    format!("InsertService: asset {id} could not be loaded");
                                host::resume_thread(
                                    lua,
                                    host,
                                    thread,
                                    MultiValue::new(),
                                    Some(Value::String(lua.create_string(message)?)),
                                )?;
                            }
                        }
                    } else {
                        let message = format!("InsertService: asset {id} could not be loaded");
                        host::resume_thread(
                            lua,
                            host,
                            thread,
                            MultiValue::from_vec(vec![
                                Value::Nil,
                                Value::String(lua.create_string(message)?),
                            ]),
                            None,
                        )?;
                    }
                }
            }
        }
    }
    Ok(())
}

enum ReadyWait {
    Preload {
        thread: u64,
        keys: Vec<String>,
        callback: Option<Function>,
    },
    LoadAsset {
        thread: u64,
        id: i64,
        status: ContentStatus,
    },
}
