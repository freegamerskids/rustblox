//! Engine-service members that are not backed by a server provider.
//!
//! These classes are services, sessions or host-owned utility objects whose
//! behaviour is local to the client or server process. Each member is
//! implemented against its documented semantics:
//!
//! - `PhysicsService` shares the physics world's collision-group registry
//!   ([`crate::world::WorldQueries`]) and keeps the deprecated id-based
//!   registry locally;
//! - `CaptureService` runs the capture session state machine;
//! - `ControlState` stores typed fields with the documented clamping;
//! - `AuroraService` and `AuroraScriptService` expose the deprecated Aurora
//!   surface with deterministic empty results;
//! - `VoiceChatInternal` stores the local voice-chat settings without a
//!   voice transport;
//! - the small service families below answer with their documented local
//!   behaviour, and raise a typed error where the behaviour needs a backend
//!   this host does not run.
//!
//! Public documentation: <https://create.roblox.com/docs/reference/engine>.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Table, Value};
use rbx_dom::Instance;
use rbx_math::{Rect, UDim2, Vector2, Vector3};
use rbx_variant::{Ref, Variant};

use crate::convert::{lua_to_variant, variant_to_lua};
use crate::datatypes::path::Path2DControlPoint;
use crate::enum_api::{self, EnumItemData};
use crate::error::ScriptError;
use crate::host::{HostState, ScriptContextKind};
use crate::instance_api::{self, InstanceData};
use crate::signal_api;

/// Builds the default value of one `ControlState` field.
type ControlFieldAdder = fn(&[Value]) -> mlua::Result<ControlField>;

/// The resolved value of one `ControlState` field.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ControlField {
    /// A boolean field.
    Bool(bool),
    /// A `CFrame` field.
    CFrame(rbx_math::CFrame),
    /// An instance reference field.
    Instance(Option<Ref>),
    /// An integer field clamped to its declared range.
    Int { value: i64, min: i64, max: i64 },
    /// A number field clamped to its declared range.
    Number { value: f64, min: f64, max: f64 },
    /// A unit `Vector3` field.
    UnitVector3(Vector3),
    /// A `Vector2` field clamped to a maximum magnitude.
    Vector2 { value: Vector2, max_magnitude: f64 },
    /// A `Vector3` field clamped to a maximum magnitude.
    Vector3 { value: Vector3, max_magnitude: f64 },
}

/// One `ControlState` instance's schema and snapshots.
#[derive(Debug, Clone, Default)]
pub(crate) struct ControlStateStore {
    /// Field names in declaration order.
    pub fields: Vec<(String, ControlField)>,
    /// The current field values, in declaration order.
    pub current: Vec<ControlField>,
    /// The values before the most recent update.
    pub previous: Vec<ControlField>,
    /// The values last observed by a replication consumer.
    pub last_observed: Vec<ControlField>,
}

impl ControlStateStore {
    fn values(&self, frame: u32) -> Option<&Vec<ControlField>> {
        match frame {
            0 => Some(&self.current),
            1 => Some(&self.previous),
            2 => Some(&self.last_observed),
            _ => None,
        }
    }
}

/// One `TestCase` being run directly by a script.
#[derive(Debug, Default)]
pub(crate) struct TestCaseState {
    /// Whether `EndTest` has run.
    pub ended: bool,
    /// Failure messages recorded by `Check`/`Require`.
    pub failures: Vec<String>,
    /// Tags reported by `GetTestTags`.
    pub tags: Vec<String>,
}

/// The `CaptureService` session state.
#[derive(Debug, Default)]
pub(crate) struct CaptureState {
    /// Whether a video recording is active.
    pub video_active: bool,
    /// The callback awaiting the end of the active video recording.
    pub video_callback: Option<Function>,
    /// The number of captures handed out, for synthetic content ids.
    pub captures: u64,
}

/// A voice-chat participant record.
#[derive(Debug, Clone, Default)]
pub(crate) struct VoiceParticipant {
    /// The participant's user id.
    pub user_id: i64,
    /// Whether the participant publishes audio.
    pub muted: bool,
}

/// The local `VoiceChatInternal` state.
#[derive(Debug, Default)]
pub(crate) struct VoiceState {
    /// Whether the local user joined voice chat.
    pub joined: bool,
    /// Whether voice chat is available on this host.
    pub available: bool,
    /// Whether publishing is paused.
    pub publish_paused: bool,
    /// Whether subscription is paused.
    pub subscribe_paused: bool,
    /// The selected microphone device.
    pub mic_device: Option<String>,
    /// Known microphone devices.
    pub mic_devices: Vec<String>,
    /// Participants of the joined voice channel.
    pub participants: Vec<VoiceParticipant>,
}

/// Engine-service state owned by one script context.
#[derive(Debug, Default)]
pub(crate) struct EngineState {
    /// Deprecated collision-group ids, by name (`0` is `Default`).
    pub collision_ids: HashMap<String, i64>,
    /// `ControlState` instances.
    pub control_states: HashMap<Ref, ControlStateStore>,
    /// `Path2D` control points.
    pub path_points: HashMap<Ref, Vec<Path2DControlPoint>>,
    /// `TestCase` instances being run directly.
    pub test_cases: HashMap<Ref, TestCaseState>,
    /// Capture sessions.
    pub capture: CaptureState,
    /// Voice-chat state.
    pub voice: VoiceState,
    /// The local `SetTeleportGui` referent.
    pub teleport_gui: Option<Ref>,
    /// Server attributes stored by `MatchmakingService`.
    pub server_attributes: HashMap<String, Variant>,
    /// `MaterialService` base-material overrides, keyed by `Material` value.
    pub material_overrides: HashMap<u32, String>,
    /// The selected `SoundService` input device.
    pub sound_input_device: Option<String>,
    /// The `LogService` history, oldest first.
    pub logs: Vec<LogEntry>,
    /// Live loggers by full path.
    pub loggers: HashMap<String, Ref>,
    /// The full path of each live logger.
    pub logger_paths: HashMap<Ref, String>,
    /// `TestCoordinatorService` signals, by topic.
    pub coordinator_signals: HashMap<String, Vec<Table>>,
    /// `TestCoordinatorService` participants, by id.
    pub coordinator_participants: HashMap<String, Ref>,
    /// Feature-matching tables by instance.
    pub feature_tables: HashMap<Ref, FeatureTableData>,
    /// Feature-matching sessions by instance.
    pub feature_sessions: HashMap<Ref, FeatureSessionData>,
    /// Recommendation items by `ItemId`.
    pub recommendation_items: HashMap<String, Table>,
    /// Deprecated `GlobalDataStore:OnUpdate` connection ids.
    pub datastore_updates: Vec<u64>,
    /// The next `OnUpdate` connection id.
    pub next_datastore_update: u64,
    /// Whether a `MessageOut` handler is currently running.
    pub in_message_out: bool,
    /// `ConfigService` test values.
    pub config_testing: HashMap<String, Variant>,
    /// `ContextActionService` touch-button labels, by action name.
    pub action_labels: HashMap<String, ActionLabel>,
    /// Locally registered keyframe sequences by content id.
    pub registered_keyframes: HashMap<String, Ref>,
    /// Locally registered animation clips by content id.
    pub registered_animations: HashMap<String, Ref>,
    /// Animated-image clips by content key and clip name.
    pub animated_clips: HashMap<String, HashMap<String, Vec<(String, f64)>>>,
    /// The next locally registered animation content id.
    pub next_animation_registration: u64,
    /// `JointsService:SetJoinAfterMove*` state.
    pub join_after_move: Option<Ref>,
    /// `ModerationService` violation processors.
    pub violation_processors: Vec<(u64, i64, Function)>,
    /// `ModerationService` reviewable-content processors.
    pub reviewable_processors: Vec<(u64, i64, Function)>,
    /// The next moderation processor connection id.
    pub next_moderation_id: u64,
}

/// One `ContextActionService` touch-button label.
#[derive(Debug, Clone, Default)]
pub(crate) struct ActionLabel {
    /// The button title.
    pub title: String,
    /// The button description.
    pub description: String,
    /// The button image.
    pub image: String,
    /// The button position.
    pub position: Option<UDim2>,
}

/// One `LogService` history entry.
#[derive(Debug, Clone)]
pub(crate) struct LogEntry {
    /// The rendered message.
    pub message: String,
    /// The numeric `MessageType` value.
    pub message_type: u32,
    /// The emission time in seconds.
    pub timestamp: f64,
    /// The structured context, when the caller supplied one.
    pub context: Option<Table>,
    /// The logger path that emitted the entry, when not the service.
    pub logger: Option<String>,
}

/// One `FeatureMatchingTable` column description.
#[derive(Debug, Clone, Default)]
pub(crate) struct FeatureTableData {
    /// The feature column count.
    pub dimensions: usize,
    /// The schema dictionary passed to `CreateTable`.
    pub schema: Option<Table>,
    /// Row count.
    pub rows: usize,
}

/// One `FeatureMatchingSession`.
#[derive(Debug, Clone, Default)]
pub(crate) struct FeatureSessionData {
    /// The schema name.
    pub schema_name: String,
    /// Feature dimensions.
    pub dimensions: usize,
    /// Row count.
    pub rows: usize,
    /// Channel names.
    pub channels: Vec<String>,
    /// Tag column names.
    pub tag_columns: Vec<String>,
}

/// A Luau-visible function that raises a typed engine error.
fn typed_error(
    lua: &Lua,
    class: &'static str,
    member: &'static str,
    reason: &'static str,
) -> mlua::Result<Function> {
    lua.create_function(move |_, _: MultiValue| -> mlua::Result<()> {
        Err(mlua::Error::RuntimeError(format!(
            "{class}.{member} is not supported by this host: {reason}"
        )))
    })
}

/// Requires the receiver to be an instance of `class`.
fn receiver(this: &AnyUserData, class: &str, member: &str) -> mlua::Result<Instance> {
    let data = this.borrow::<InstanceData>().map_err(|_| {
        mlua::Error::RuntimeError(format!("{member} expects an instance of {class}"))
    })?;
    if data.instance.class_name() != class {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a {class} method"
        )));
    }
    Ok(data.instance.clone())
}

/// Reads an instance argument.
fn instance_arg(value: &Value, member: &str, expected: &str) -> mlua::Result<Instance> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' ({expected} expected)"
        )));
    };
    let Ok(data) = userdata.borrow::<InstanceData>() else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' ({expected} expected)"
        )));
    };
    let metadata = data.host.borrow().metadata.clone();
    if !crate::host::is_a(metadata.as_ref(), data.instance.class_name(), expected) {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' ({expected} expected)"
        )));
    }
    Ok(data.instance.clone())
}

/// Reads one enum item argument.
fn enum_item_arg(value: &Value, enum_name: &str, member: &str) -> mlua::Result<(String, u32)> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.{enum_name} expected)"
        )));
    };
    let item = userdata.borrow::<EnumItemData>().map_err(|_| {
        mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.{enum_name} expected)"
        ))
    })?;
    if item.enum_name != enum_name {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.{enum_name} expected)"
        )));
    }
    Ok((item.item_name.clone(), item.value))
}

/// Builds one enum item value.
fn enum_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enum_name: &str,
    item_name: &str,
) -> mlua::Result<Value> {
    enum_api::item_value(lua, host, enum_name, item_name)
        .map(Value::UserData)
        .map_err(mlua::Error::from)
}

/// Creates an engine-owned instance of `class` and returns its userdata.
fn new_instance(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    class: &str,
) -> mlua::Result<AnyUserData> {
    let dom = host.borrow().dom.clone();
    let instance = dom
        .create_for_load(class)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    instance_api::instance_value(lua, host, &instance).map_err(mlua::Error::from)
}

/// Reads a string property, or the empty string.
fn string_property(instance: &Instance, name: &str) -> String {
    match instance.get_property(name) {
        Some(Variant::String(value)) => value,
        _ => String::new(),
    }
}

/// Whether the host is the server side of the session.
fn is_server(host: &Rc<RefCell<HostState>>) -> bool {
    host.borrow().kind == ScriptContextKind::Server
}

/// The white for the physics provider, as a typed script error.
fn physics_provider(
    host: &Rc<RefCell<HostState>>,
) -> mlua::Result<Rc<RefCell<dyn crate::world::WorldQueries>>> {
    host.borrow()
        .world
        .clone()
        .ok_or_else(|| mlua::Error::RuntimeError(crate::WorldQueryError::NoProvider.to_string()))
}

/// Registers every member implemented by this module.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: HashMap<(String, String), Function> = HashMap::new();
    install_physics(lua, host, &mut methods)?;
    install_capture(lua, host, &mut methods)?;
    install_voice(lua, host, &mut methods)?;
    install_aurora(lua, host, &mut methods)?;
    install_control_state(lua, host, &mut methods)?;
    install_misc_services(lua, host, &mut methods)?;
    install_path(lua, host, &mut methods)?;
    install_logging(lua, host, &mut methods)?;
    install_animation_providers(lua, host, &mut methods)?;
    install_feature_matching(lua, host, &mut methods)?;
    install_insert_service(lua, host, &mut methods)?;
    install_encoding(lua, host, &mut methods)?;
    install_test_case(lua, host, &mut methods)?;
    install_remaining(lua, host, &mut methods)?;
    host.borrow_mut().functions.service_methods.extend(methods);
    Ok(())
}

/// Registers a method under `class`.
fn insert(
    methods: &mut HashMap<(String, String), Function>,
    class: &str,
    member: &str,
    function: mlua::Result<Function>,
) -> Result<(), ScriptError> {
    methods.insert(
        (class.to_owned(), member.to_owned()),
        function.map_err(|error| ScriptError::Lua(error.to_string()))?,
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// PhysicsService
// ---------------------------------------------------------------------------

/// The deprecated id of `Default`.
const DEFAULT_COLLISION_ID: i64 = 0;

/// The documented collision mask of one deprecated group id.
fn collision_mask(id: i64) -> i64 {
    if (0..32).contains(&id) {
        1_i64 << id
    } else {
        0
    }
}

/// The legacy id of a registered group, assigning one on first use.
fn legacy_id(host: &Rc<RefCell<HostState>>, name: &str) -> i64 {
    if name == "Default" {
        return DEFAULT_COLLISION_ID;
    }
    let mut state = host.borrow_mut();
    if let Some(id) = state.engine.collision_ids.get(name) {
        return *id;
    }
    // Find the first unused id in the documented 1..31 range. Ids assigned by
    // `CreateCollisionGroup` and by the lazy mapping must never collide.
    let used: std::collections::HashSet<i64> =
        state.engine.collision_ids.values().copied().collect();
    let id = (1..32).find(|id| !used.contains(id)).unwrap_or(0);
    state.engine.collision_ids.insert(name.to_owned(), id);
    id
}

/// The group name registered at one legacy id, or the empty string.
fn legacy_name(host: &Rc<RefCell<HostState>>, id: i64) -> Option<String> {
    if id == DEFAULT_COLLISION_ID {
        return Some("Default".to_owned());
    }
    let state = host.borrow();
    state
        .engine
        .collision_ids
        .iter()
        .find(|(_, value)| **value == id)
        .map(|(name, _)| name.clone())
}

/// Builds one `{id, mask, name}` collision-group record.
fn collision_group_table(lua: &Lua, id: i64, name: &str) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("id", id)?;
    table.set("mask", collision_mask(id))?;
    table.set("name", name)?;
    Ok(table)
}

/// Registers the `PhysicsService` members.
fn install_physics(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "GetMaxCollisionGroups",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "PhysicsService", "GetMaxCollisionGroups")?;
                Ok(physics_provider(&host)?.borrow_mut().max_collision_groups() as i64)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "GetRegisteredCollisionGroups",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "PhysicsService", "GetRegisteredCollisionGroups")?;
                let names = physics_provider(&host)?
                    .borrow_mut()
                    .registered_collision_groups();
                let table = lua.create_table()?;
                for (index, name) in names.iter().enumerate() {
                    let record = lua.create_table()?;
                    record.set("name", name.as_str())?;
                    record.set("mask", collision_mask(index as i64))?;
                    table.raw_set(index + 1, record)?;
                }
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "GetCollisionGroups",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "PhysicsService", "GetCollisionGroups")?;
                let names = physics_provider(&host)?
                    .borrow_mut()
                    .registered_collision_groups();
                let mut ids: Vec<(i64, String)> = names
                    .into_iter()
                    .map(|name| {
                        let id = legacy_id(&host, &name);
                        (id, name)
                    })
                    .collect();
                ids.sort_by_key(|(id, _)| *id);
                let table = lua.create_table()?;
                for (index, (id, name)) in ids.into_iter().enumerate() {
                    table.raw_set(index + 1, collision_group_table(lua, id, &name)?)?;
                }
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "GetCollisionGroupId",
            lua.create_function(move |_, (this, name): (AnyUserData, String)| {
                receiver(&this, "PhysicsService", "GetCollisionGroupId")?;
                if !physics_provider(&host)?
                    .borrow_mut()
                    .is_collision_group_registered(&name)
                {
                    return Err(mlua::Error::RuntimeError(format!(
                        "GetCollisionGroupId: no collision group called {name}"
                    )));
                }
                Ok(legacy_id(&host, &name))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "GetCollisionGroupName",
            lua.create_function(move |_, (this, id): (AnyUserData, i64)| {
                receiver(&this, "PhysicsService", "GetCollisionGroupName")?;
                let max = physics_provider(&host)?.borrow_mut().max_collision_groups() as i64;
                if !(0..max).contains(&id) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "GetCollisionGroupName: {id} is outside the valid collision group id range"
                    )));
                }
                Ok(legacy_name(&host, id).unwrap_or_default())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "IsCollisionGroupRegistered",
            lua.create_function(move |_, (this, name): (AnyUserData, String)| {
                receiver(&this, "PhysicsService", "IsCollisionGroupRegistered")?;
                Ok(physics_provider(&host)?
                    .borrow_mut()
                    .is_collision_group_registered(&name))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "CollisionGroupsAreCollidable",
            lua.create_function(
                move |_, (this, first, second): (AnyUserData, String, String)| {
                    receiver(&this, "PhysicsService", "CollisionGroupsAreCollidable")?;
                    Ok(physics_provider(&host)?
                        .borrow_mut()
                        .collision_groups_are_collidable(&first, &second))
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "RegisterCollisionGroup",
            lua.create_function(move |_, (this, name): (AnyUserData, String)| {
                receiver(&this, "PhysicsService", "RegisterCollisionGroup")?;
                require_server(&host, "RegisterCollisionGroup")?;
                physics_provider(&host)?
                    .borrow_mut()
                    .register_collision_group(&name)
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "UnregisterCollisionGroup",
            lua.create_function(move |_, (this, name): (AnyUserData, String)| {
                receiver(&this, "PhysicsService", "UnregisterCollisionGroup")?;
                require_server(&host, "UnregisterCollisionGroup")?;
                physics_provider(&host)?
                    .borrow_mut()
                    .unregister_collision_group(&name)
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "RenameCollisionGroup",
            lua.create_function(move |_, (this, from, to): (AnyUserData, String, String)| {
                receiver(&this, "PhysicsService", "RenameCollisionGroup")?;
                require_server(&host, "RenameCollisionGroup")?;
                physics_provider(&host)?
                    .borrow_mut()
                    .rename_collision_group(&from, &to)
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "CollisionGroupSetCollidable",
            lua.create_function(
                move |_, (this, first, second, collidable): (AnyUserData, String, String, bool)| {
                    receiver(&this, "PhysicsService", "CollisionGroupSetCollidable")?;
                    require_server(&host, "CollisionGroupSetCollidable")?;
                    physics_provider(&host)?
                        .borrow_mut()
                        .set_collision_groups_collidable(&first, &second, collidable)
                        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "CreateCollisionGroup",
            lua.create_function(move |_, (this, name): (AnyUserData, String)| {
                receiver(&this, "PhysicsService", "CreateCollisionGroup")?;
                require_server(&host, "CreateCollisionGroup")?;
                physics_provider(&host)?
                    .borrow_mut()
                    .register_collision_group(&name)
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                Ok(legacy_id(&host, &name))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "RemoveCollisionGroup",
            lua.create_function(move |_, (this, name): (AnyUserData, String)| {
                receiver(&this, "PhysicsService", "RemoveCollisionGroup")?;
                require_server(&host, "RemoveCollisionGroup")?;
                if name == "Default" {
                    return Err(mlua::Error::RuntimeError(
                        "RemoveCollisionGroup: the Default collision group is reserved".to_owned(),
                    ));
                }
                let _ = physics_provider(&host)?
                    .borrow_mut()
                    .unregister_collision_group(&name);
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "SetPartCollisionGroup",
            lua.create_function(move |_, (this, part, name): (AnyUserData, Value, String)| {
                receiver(&this, "PhysicsService", "SetPartCollisionGroup")?;
                let part = instance_arg(&part, "SetPartCollisionGroup", "BasePart")?;
                if !physics_provider(&host)?
                    .borrow_mut()
                    .is_collision_group_registered(&name)
                {
                    return Err(mlua::Error::RuntimeError(format!(
                        "SetPartCollisionGroup: no collision group called {name}"
                    )));
                }
                part.set_property("CollisionGroup", Variant::String(name))
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PhysicsService",
            "CollisionGroupContainsPart",
            lua.create_function(move |_, (this, name, part): (AnyUserData, String, Value)| {
                receiver(&this, "PhysicsService", "CollisionGroupContainsPart")?;
                let part = instance_arg(&part, "CollisionGroupContainsPart", "BasePart")?;
                if !physics_provider(&host)?
                    .borrow_mut()
                    .is_collision_group_registered(&name)
                {
                    return Err(mlua::Error::RuntimeError(format!(
                        "CollisionGroupContainsPart: no collision group called {name}"
                    )));
                }
                Ok(string_property(&part, "CollisionGroup") == name)
            }),
        )?;
    }
    Ok(())
}

/// Requires the server side for a collision-group mutation.
fn require_server(host: &Rc<RefCell<HostState>>, member: &str) -> mlua::Result<()> {
    if is_server(host) {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(format!(
            "{member} can only be called from the server"
        )))
    }
}

// ---------------------------------------------------------------------------
// CaptureService
// ---------------------------------------------------------------------------

/// The synthetic content id of one host-owned capture.
fn capture_content_id(index: u64) -> String {
    format!("rbxasset://captures/{index}")
}

/// The `Enum.CaptureType` item name of a capture kind.
fn capture_type_name(video: bool) -> &'static str {
    if video { "Video" } else { "Screenshot" }
}

/// Fires one `CaptureService` event.
fn fire_capture_event(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    service: &Instance,
    name: &str,
    args: Vec<Value>,
) -> mlua::Result<()> {
    signal_api::fire_named(lua, host, service.referent(), name, args).map_err(mlua::Error::from)
}

/// Registers the `CaptureService` members.
fn install_capture(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "CaptureScreenshot",
            lua.create_function(move |lua, (this, callback): (AnyUserData, Function)| {
                let service = receiver(&this, "CaptureService", "CaptureScreenshot")?;
                let capture_type = enum_value(lua, &host, "CaptureType", capture_type_name(false))?;
                fire_capture_event(
                    lua,
                    &host,
                    &service,
                    "CaptureBegan",
                    vec![capture_type.clone()],
                )?;
                let index = {
                    let mut state = host.borrow_mut();
                    state.engine.capture.captures += 1;
                    state.engine.capture.captures
                };
                fire_capture_event(lua, &host, &service, "CaptureEnded", vec![capture_type])?;
                let content = lua.create_string(capture_content_id(index))?;
                callback.call::<()>(Value::String(content))?;
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "TakeScreenshotCaptureAsync",
            lua.create_function(
                move |lua, (this, callback, _params): (AnyUserData, Function, Option<Table>)| {
                    let service = receiver(&this, "CaptureService", "TakeScreenshotCaptureAsync")?;
                    let capture_type =
                        enum_value(lua, &host, "CaptureType", capture_type_name(false))?;
                    fire_capture_event(
                        lua,
                        &host,
                        &service,
                        "CaptureBegan",
                        vec![capture_type.clone()],
                    )?;
                    let index = {
                        let mut state = host.borrow_mut();
                        state.engine.capture.captures += 1;
                        state.engine.capture.captures
                    };
                    fire_capture_event(lua, &host, &service, "CaptureEnded", vec![capture_type])?;
                    let result = enum_value(lua, &host, "ScreenshotCaptureResult", "Success")?;
                    let capture = new_instance(lua, &host, "ScreenshotCapture")?;
                    capture
                        .borrow_mut::<InstanceData>()?
                        .instance
                        .load_property("ContentId", Variant::String(capture_content_id(index)))
                        .ok();
                    callback.call::<()>((Value::UserData(capture),))?;
                    let _ = result;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "StartVideoCaptureAsync",
            lua.create_function(
                move |lua, (this, callback, _params): (AnyUserData, Function, Option<Table>)| {
                    let service = receiver(&this, "CaptureService", "StartVideoCaptureAsync")?;
                    let (active, started) = {
                        let mut state = host.borrow_mut();
                        if state.engine.capture.video_active {
                            (true, false)
                        } else {
                            state.engine.capture.video_active = true;
                            state.engine.capture.video_callback = Some(callback.clone());
                            (false, true)
                        }
                    };
                    if active {
                        return enum_value(
                            lua,
                            &host,
                            "VideoCaptureStartedResult",
                            "CapturingAlready",
                        );
                    }
                    if started {
                        let capture_type =
                            enum_value(lua, &host, "CaptureType", capture_type_name(true))?;
                        fire_capture_event(
                            lua,
                            &host,
                            &service,
                            "CaptureBegan",
                            vec![capture_type],
                        )?;
                    }
                    enum_value(lua, &host, "VideoCaptureStartedResult", "Success")
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "StopVideoCapture",
            lua.create_function(move |lua, this: AnyUserData| {
                let service = receiver(&this, "CaptureService", "StopVideoCapture")?;
                let callback = {
                    let mut state = host.borrow_mut();
                    if !state.engine.capture.video_active {
                        None
                    } else {
                        state.engine.capture.video_active = false;
                        state.engine.capture.video_callback.take()
                    }
                };
                let Some(callback) = callback else {
                    return Ok(());
                };
                let capture_type = enum_value(lua, &host, "CaptureType", capture_type_name(true))?;
                fire_capture_event(lua, &host, &service, "CaptureEnded", vec![capture_type])?;
                // The host has no video encoder; the recording ends with the
                // documented device failure and no capture object.
                let result = enum_value(lua, &host, "VideoCaptureResult", "NoDeviceSupport")?;
                callback.call::<()>((result, Value::Nil))?;
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "GetDeviceInfo",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "CaptureService", "GetDeviceInfo")?;
                let table = lua.create_table()?;
                table.set("hasCamera", false)?;
                table.set("hasMicrophone", false)?;
                table.set("canCaptureVideo", false)?;
                table.set("canCaptureScreenshot", false)?;
                let _ = &host;
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "InternalCheckPlayabilityAsync",
            lua.create_function(move |_, (this, _universe_id): (AnyUserData, Option<i64>)| {
                receiver(&this, "CaptureService", "InternalCheckPlayabilityAsync")?;
                // The local host runs a single experience with no remote
                // playback entitlement to check.
                let _ = &host;
                Ok(false)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "InternalGetStartPlaceIdAsync",
            lua.create_function(move |_, (this, _universe_id): (AnyUserData, Option<i64>)| {
                receiver(&this, "CaptureService", "InternalGetStartPlaceIdAsync")?;
                let _ = &host;
                Ok(0_i64)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "PromptCaptureGalleryPermissionAsync",
            lua.create_function(
                move |_, (this, _permission): (AnyUserData, Option<Value>)| {
                    receiver(
                        &this,
                        "CaptureService",
                        "PromptCaptureGalleryPermissionAsync",
                    )?;
                    let _ = &host;
                    // No gallery exists on this host, so the user cannot grant
                    // permission.
                    Ok(false)
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "ReadCapturesFromGalleryAsync",
            lua.create_function(
                move |lua, (this, _filters, _all): (AnyUserData, Option<Table>, Option<bool>)| {
                    receiver(&this, "CaptureService", "ReadCapturesFromGalleryAsync")?;
                    let result = enum_value(
                        lua,
                        &host,
                        "ReadCapturesFromGalleryResult",
                        "NeedPermission",
                    )?;
                    Ok((result, Value::Nil))
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "PromptSaveCapturesToGallery",
            lua.create_function(
                move |lua, (this, captures, callback): (AnyUserData, Table, Function)| {
                    receiver(&this, "CaptureService", "PromptSaveCapturesToGallery")?;
                    let results = lua.create_table()?;
                    for value in captures.sequence_values::<Value>() {
                        let value = value?;
                        results.set(value, false)?;
                    }
                    let _ = &host;
                    callback.call::<()>(results)?;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "PromptShareCapture",
            lua.create_function(
                move |_,
                      (this, _content, _launch_data, _accepted, denied): (
                    AnyUserData,
                    Value,
                    Option<String>,
                    Option<Function>,
                    Option<Function>,
                )| {
                    receiver(&this, "CaptureService", "PromptShareCapture")?;
                    let _ = &host;
                    if let Some(denied) = denied {
                        denied.call::<()>(())?;
                    }
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "StartUploadCaptureAsync",
            lua.create_function(move |lua, (this, capture): (AnyUserData, Value)| {
                receiver(&this, "CaptureService", "StartUploadCaptureAsync")?;
                let _ = capture;
                let _ = &host;
                let result = enum_value(lua, &host, "UploadCaptureResult", "NeedPermission")?;
                Ok((result, Value::String(lua.create_string("")?)))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "CheckUploadCaptureStatusAsync",
            lua.create_function(move |lua, (this, _token): (AnyUserData, String)| {
                receiver(&this, "CaptureService", "CheckUploadCaptureStatusAsync")?;
                let _ = &host;
                let result = enum_value(lua, &host, "UploadCaptureResult", "UploadFailed")?;
                Ok((result, 0_i64))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CaptureService",
            "UploadCaptureAsync",
            lua.create_function(move |lua, (this, _capture): (AnyUserData, Value)| {
                receiver(&this, "CaptureService", "UploadCaptureAsync")?;
                let _ = &host;
                let result = enum_value(lua, &host, "UploadCaptureResult", "NeedPermission")?;
                Ok((result, 0_i64))
            }),
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// VoiceChatInternal
// ---------------------------------------------------------------------------

/// Registers the `VoiceChatInternal` members.
fn install_voice(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "GetVoiceChatApiVersion",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "VoiceChatInternal", "GetVoiceChatApiVersion")?;
                // The engine's local voice-chat API version.
                let _ = &host;
                Ok(1_i64)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "GetVoiceChatAvailable",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "VoiceChatInternal", "GetVoiceChatAvailable")?;
                Ok(host.borrow().engine.voice.available)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "IsVoiceEnabledForUserIdAsync",
            lua.create_function(move |_, (this, _user_id): (AnyUserData, i64)| {
                receiver(&this, "VoiceChatInternal", "IsVoiceEnabledForUserIdAsync")?;
                Ok(host.borrow().engine.voice.available)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "IsPublishPaused",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "VoiceChatInternal", "IsPublishPaused")?;
                Ok(host.borrow().engine.voice.publish_paused)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "IsSubscribePaused",
            lua.create_function(move |_, (this, user_id): (AnyUserData, Option<i64>)| {
                receiver(&this, "VoiceChatInternal", "IsSubscribePaused")?;
                let state = host.borrow();
                Ok(state.engine.voice.subscribe_paused
                    || user_id.is_some_and(|user_id| {
                        state
                            .engine
                            .voice
                            .participants
                            .iter()
                            .any(|participant| participant.user_id == user_id)
                    }))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "PublishPause",
            lua.create_function(move |_, (this, paused): (AnyUserData, bool)| {
                receiver(&this, "VoiceChatInternal", "PublishPause")?;
                host.borrow_mut().engine.voice.publish_paused = paused;
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "SubscribePause",
            lua.create_function(
                move |_, (this, _user_id, paused): (AnyUserData, i64, bool)| {
                    receiver(&this, "VoiceChatInternal", "SubscribePause")?;
                    if paused {
                        host.borrow_mut().engine.voice.subscribe_paused = true;
                    }
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "SubscribePauseAll",
            lua.create_function(move |_, (this, paused): (AnyUserData, bool)| {
                receiver(&this, "VoiceChatInternal", "SubscribePauseAll")?;
                host.borrow_mut().engine.voice.subscribe_paused = paused;
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "JoinByGroupId",
            lua.create_function(move |_, (this, group_id): (AnyUserData, String)| {
                receiver(&this, "VoiceChatInternal", "JoinByGroupId")?;
                let mut state = host.borrow_mut();
                if !state.engine.voice.available {
                    return Ok(false);
                }
                state.engine.voice.joined = !group_id.is_empty();
                Ok(state.engine.voice.joined)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "JoinByGroupIdToken",
            lua.create_function(
                move |_, (this, group_id, _token): (AnyUserData, String, Option<String>)| {
                    receiver(&this, "VoiceChatInternal", "JoinByGroupIdToken")?;
                    let mut state = host.borrow_mut();
                    if !state.engine.voice.available {
                        return Ok(false);
                    }
                    state.engine.voice.joined = !group_id.is_empty();
                    Ok(state.engine.voice.joined)
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "Leave",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "VoiceChatInternal", "Leave")?;
                let mut state = host.borrow_mut();
                state.engine.voice.joined = false;
                state.engine.voice.participants.clear();
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "GetParticipants",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "VoiceChatInternal", "GetParticipants")?;
                let state = host.borrow();
                let table = lua.create_table()?;
                for (index, participant) in state.engine.voice.participants.iter().enumerate() {
                    let record = lua.create_table()?;
                    record.set("userId", participant.user_id)?;
                    record.set("muted", participant.muted)?;
                    table.raw_set(index + 1, record)?;
                }
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "GetMicDevices",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "VoiceChatInternal", "GetMicDevices")?;
                let state = host.borrow();
                let table = lua.create_table()?;
                for (index, device) in state.engine.voice.mic_devices.iter().enumerate() {
                    table.raw_set(index + 1, device.as_str())?;
                }
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "SetMicDevice",
            lua.create_function(move |_, (this, device): (AnyUserData, String)| {
                receiver(&this, "VoiceChatInternal", "SetMicDevice")?;
                host.borrow_mut().engine.voice.mic_device = Some(device);
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatInternal",
            "GetAudioProcessingSettings",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "VoiceChatInternal", "GetAudioProcessingSettings")?;
                let _ = &host;
                let table = lua.create_table()?;
                table.set("echoCancellation", true)?;
                table.set("noiseSuppression", true)?;
                table.set("automaticGainControl", true)?;
                Ok(table)
            }),
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Aurora
// ---------------------------------------------------------------------------

/// Registers the deprecated `AuroraService` and `AuroraScriptService` members.
fn install_aurora(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    let unavailable: [(&str, &str, &str); 10] = [
        (
            "AuroraService",
            "GetServerView",
            "client-side prediction is not run by this host",
        ),
        (
            "AuroraService",
            "StartPrediction",
            "client-side prediction is not run by this host",
        ),
        (
            "AuroraService",
            "StopPrediction",
            "client-side prediction is not run by this host",
        ),
        (
            "AuroraService",
            "UpdateProperties",
            "client-side prediction is not run by this host",
        ),
        (
            "AuroraService",
            "StepPhysics",
            "client-side prediction is not run by this host",
        ),
        (
            "AuroraService",
            "SetReplicationLag",
            "client-side prediction is not run by this host",
        ),
        (
            "AuroraService",
            "ShowDebugVisualizer",
            "client-side prediction is not run by this host",
        ),
        (
            "AuroraService",
            "PlayInputRecording",
            "input recording is not run by this host",
        ),
        (
            "AuroraService",
            "StartInputRecording",
            "input recording is not run by this host",
        ),
        (
            "AuroraService",
            "StopInputRecording",
            "input recording is not run by this host",
        ),
    ];
    for (class, member, reason) in unavailable {
        insert(
            methods,
            class,
            member,
            typed_error(lua, class, member, reason),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AuroraService",
            "GetPredictedInstances",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "AuroraService", "GetPredictedInstances")?;
                let _ = &host;
                lua.create_table()
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AuroraService",
            "IsInstancePredicted",
            lua.create_function(move |_, (this, _target): (AnyUserData, Value)| {
                receiver(&this, "AuroraService", "IsInstancePredicted")?;
                let _ = &host;
                Ok(false)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AuroraService",
            "GetWorldStepId",
            constant_host_int(lua, host.clone(), "AuroraService", "GetWorldStepId"),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AuroraService",
            "GetRemoteWorldStepId",
            constant_host_int(lua, host.clone(), "AuroraService", "GetRemoteWorldStepId"),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AuroraScriptService",
            "FindBinding",
            lua.create_function(
                move |_, (this, _instance, _name): (AnyUserData, Value, String)| {
                    receiver(&this, "AuroraScriptService", "FindBinding")?;
                    let _ = &host;
                    Ok(Value::Nil)
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AuroraScriptService",
            "FindBindings",
            lua.create_function(move |lua, (this, _instance): (AnyUserData, Value)| {
                receiver(&this, "AuroraScriptService", "FindBindings")?;
                let _ = &host;
                lua.create_table()
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AuroraScriptService",
            "GetAllCollections",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "AuroraScriptService", "GetAllCollections")?;
                let _ = &host;
                lua.create_table()
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AuroraScriptService",
            "GetLocalFrameId",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "AuroraScriptService", "GetLocalFrameId")?;
                let _ = &host;
                Ok(0_i64)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AuroraScriptService",
            "SendMessage",
            lua.create_function(
                move |_,
                      (this, _instance, _behavior, _function, _args): (
                    AnyUserData,
                    Value,
                    String,
                    String,
                    Option<Value>,
                )| {
                    receiver(&this, "AuroraScriptService", "SendMessage")?;
                    let _ = &host;
                    Ok(())
                },
            ),
        )?;
    }
    Ok(())
}

/// A zero-argument integer method that validates its receiver.
fn constant_host_int(
    lua: &Lua,
    host: Rc<RefCell<HostState>>,
    class: &'static str,
    member: &'static str,
) -> mlua::Result<Function> {
    let _ = host;
    lua.create_function(move |_, this: AnyUserData| {
        receiver(&this, class, member)?;
        Ok(0_i64)
    })
}

// ---------------------------------------------------------------------------
// ControlState
// ---------------------------------------------------------------------------

/// The clamped value of one field write, or `None` when it is invalid.
fn field_from_variant(schema: &ControlField, value: &Value) -> mlua::Result<ControlField> {
    match schema {
        ControlField::Bool(_) => Ok(ControlField::Bool(value.as_boolean().unwrap_or(false))),
        ControlField::CFrame(_) => {
            let Value::UserData(userdata) = value else {
                return Err(mlua::Error::RuntimeError(
                    "ControlState field expects a CFrame".to_owned(),
                ));
            };
            let cframe = userdata
                .borrow::<crate::datatypes::LuaType<rbx_math::CFrame>>()
                .map(|value| value.0)
                .map_err(|_| {
                    mlua::Error::RuntimeError("ControlState field expects a CFrame".to_owned())
                })?;
            Ok(ControlField::CFrame(cframe))
        }
        ControlField::Instance(_) => {
            let reference = instance_reference(value)?;
            Ok(ControlField::Instance(reference))
        }
        ControlField::Int { min, max, .. } => {
            let number = number_value(value)?;
            Ok(ControlField::Int {
                value: (number as i64).clamp(*min, *max),
                min: *min,
                max: *max,
            })
        }
        ControlField::Number { min, max, .. } => {
            let number = number_value(value)?;
            Ok(ControlField::Number {
                value: number.clamp(*min, *max),
                min: *min,
                max: *max,
            })
        }
        ControlField::UnitVector3(_) => {
            let vector = vector3_value(value)?;
            let length = (vector.x * vector.x + vector.y * vector.y + vector.z * vector.z).sqrt();
            Ok(ControlField::UnitVector3(if length > 0.0 {
                Vector3::new(vector.x / length, vector.y / length, vector.z / length)
            } else {
                Vector3::new(0.0, 0.0, 0.0)
            }))
        }
        ControlField::Vector2 { max_magnitude, .. } => {
            let vector = vector2_value(value)?;
            let length = (vector.x * vector.x + vector.y * vector.y).sqrt();
            let scale = if length > *max_magnitude as f32 && length > 0.0 {
                *max_magnitude as f32 / length
            } else {
                1.0
            };
            Ok(ControlField::Vector2 {
                value: Vector2::new(vector.x * scale, vector.y * scale),
                max_magnitude: *max_magnitude,
            })
        }
        ControlField::Vector3 { max_magnitude, .. } => {
            let vector = vector3_value(value)?;
            let length = (vector.x * vector.x + vector.y * vector.y + vector.z * vector.z).sqrt();
            let scale = if length > *max_magnitude as f32 && length > 0.0 {
                *max_magnitude as f32 / length
            } else {
                1.0
            };
            Ok(ControlField::Vector3 {
                value: Vector3::new(vector.x * scale, vector.y * scale, vector.z * scale),
                max_magnitude: *max_magnitude,
            })
        }
    }
}

/// Reads a finite number argument.
fn number_value(value: &Value) -> mlua::Result<f64> {
    match value {
        Value::Integer(value) => Ok(*value as f64),
        Value::Number(value) if value.is_finite() => Ok(*value),
        _ => Err(mlua::Error::RuntimeError(
            "ControlState field expects a finite number".to_owned(),
        )),
    }
}

/// Reads a `Vector2` argument.
fn vector2_value(value: &Value) -> mlua::Result<Vector2> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(
            "ControlState field expects a Vector2".to_owned(),
        ));
    };
    userdata
        .borrow::<crate::datatypes::LuaType<Vector2>>()
        .map(|value| value.0)
        .map_err(|_| mlua::Error::RuntimeError("ControlState field expects a Vector2".to_owned()))
}

/// Reads a `Vector3` argument.
fn vector3_value(value: &Value) -> mlua::Result<Vector3> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(
            "ControlState field expects a Vector3".to_owned(),
        ));
    };
    userdata
        .borrow::<crate::datatypes::LuaType<Vector3>>()
        .map(|value| value.0)
        .map_err(|_| mlua::Error::RuntimeError("ControlState field expects a Vector3".to_owned()))
}

/// Reads an instance argument as an optional referent.
fn instance_reference(value: &Value) -> mlua::Result<Option<Ref>> {
    match value {
        Value::Nil => Ok(None),
        Value::UserData(userdata) => {
            let data = userdata.borrow::<InstanceData>().map_err(|_| {
                mlua::Error::RuntimeError(
                    "ControlState field expects an Instance or nil".to_owned(),
                )
            })?;
            Ok(Some(data.instance.referent()))
        }
        _ => Err(mlua::Error::RuntimeError(
            "ControlState field expects an Instance or nil".to_owned(),
        )),
    }
}

/// Converts one field value to Luau.
fn field_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    field: &ControlField,
) -> mlua::Result<Value> {
    match field {
        ControlField::Bool(value) => Ok(Value::Boolean(*value)),
        ControlField::CFrame(value) => {
            variant_to_lua(lua, host, &Variant::CFrame(*value)).map_err(mlua::Error::from)
        }
        ControlField::Instance(reference) => match reference {
            Some(reference) => {
                let instance = host.borrow().instance(*reference).ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "ControlState field names an instance outside this tree".to_owned(),
                    )
                })?;
                instance_api::instance_value(lua, host, &instance)
                    .map(Value::UserData)
                    .map_err(mlua::Error::from)
            }
            None => Ok(Value::Nil),
        },
        ControlField::Int { value, .. } => Ok(Value::Integer(*value)),
        ControlField::Number { value, .. } => Ok(Value::Number(*value)),
        ControlField::UnitVector3(value) | ControlField::Vector3 { value, .. } => {
            variant_to_lua(lua, host, &Variant::Vector3(*value)).map_err(mlua::Error::from)
        }
        ControlField::Vector2 { value, .. } => {
            variant_to_lua(lua, host, &Variant::Vector2(*value)).map_err(mlua::Error::from)
        }
    }
}

/// Builds the state dictionary of one reference frame.
fn control_state_table(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    store: &ControlStateStore,
    frame: u32,
) -> mlua::Result<Table> {
    let values = store.values(frame).ok_or_else(|| {
        mlua::Error::RuntimeError("ControlState: invalid reference frame".to_owned())
    })?;
    let table = lua.create_table()?;
    for ((name, _), value) in store.fields.iter().zip(values.iter()) {
        table.set(name.as_str(), field_value(lua, host, value)?)?;
    }
    Ok(table)
}

/// The store of one `ControlState` receiver.
fn control_state_store(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    member: &str,
) -> ControlStateStore {
    let _ = member;
    host.borrow()
        .engine
        .control_states
        .get(&instance.referent())
        .cloned()
        .unwrap_or_default()
}

/// Stores a `ControlState` store.
fn set_control_state_store(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    store: ControlStateStore,
) {
    host.borrow_mut()
        .engine
        .control_states
        .insert(instance.referent(), store);
}

/// Registers the `ControlState` members.
fn install_control_state(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    let adders: [(&str, ControlFieldAdder); 8] = [
        ("AddBoolField", |args| {
            Ok(ControlField::Bool(
                args.first().and_then(Value::as_boolean).unwrap_or(false),
            ))
        }),
        ("AddCFrameField", |args| {
            let value = args.first().cloned().unwrap_or(Value::Nil);
            let Value::UserData(userdata) = value else {
                return Err(mlua::Error::RuntimeError(
                    "AddCFrameField expects a CFrame".to_owned(),
                ));
            };
            let cframe = userdata
                .borrow::<crate::datatypes::LuaType<rbx_math::CFrame>>()
                .map(|value| value.0)
                .map_err(|_| {
                    mlua::Error::RuntimeError("AddCFrameField expects a CFrame".to_owned())
                })?;
            Ok(ControlField::CFrame(cframe))
        }),
        ("AddInstanceField", |_args| Ok(ControlField::Instance(None))),
        ("AddIntField", |args| {
            let default = args.first().map(number_value).transpose()?.unwrap_or(0.0);
            let min = args
                .get(1)
                .map(number_value)
                .transpose()?
                .unwrap_or(f64::MIN);
            let max = args
                .get(2)
                .map(number_value)
                .transpose()?
                .unwrap_or(f64::MAX);
            Ok(ControlField::Int {
                value: (default as i64).clamp(min as i64, max as i64),
                min: min as i64,
                max: max as i64,
            })
        }),
        ("AddNumberField", |args| {
            let default = args.first().map(number_value).transpose()?.unwrap_or(0.0);
            let min = args
                .get(1)
                .map(number_value)
                .transpose()?
                .unwrap_or(f64::MIN);
            let max = args
                .get(2)
                .map(number_value)
                .transpose()?
                .unwrap_or(f64::MAX);
            Ok(ControlField::Number {
                value: default.clamp(min, max),
                min,
                max,
            })
        }),
        ("AddUnitVector3Field", |args| {
            let value = args.first().cloned().unwrap_or(Value::Nil);
            let vector = vector3_value(&value)?;
            let length = (vector.x * vector.x + vector.y * vector.y + vector.z * vector.z).sqrt();
            Ok(ControlField::UnitVector3(if length > 0.0 {
                Vector3::new(vector.x / length, vector.y / length, vector.z / length)
            } else {
                Vector3::new(0.0, 0.0, 0.0)
            }))
        }),
        ("AddVector2Field", |args| {
            let value = args.first().cloned().unwrap_or(Value::Nil);
            let vector = vector2_value(&value)?;
            let max_magnitude = args
                .get(1)
                .map(number_value)
                .transpose()?
                .unwrap_or(f64::INFINITY);
            Ok(ControlField::Vector2 {
                value: vector,
                max_magnitude,
            })
        }),
        ("AddVector3Field", |args| {
            let value = args.first().cloned().unwrap_or(Value::Nil);
            let vector = vector3_value(&value)?;
            let max_magnitude = args
                .get(1)
                .map(number_value)
                .transpose()?
                .unwrap_or(f64::INFINITY);
            Ok(ControlField::Vector3 {
                value: vector,
                max_magnitude,
            })
        }),
    ];
    for (member, build) in adders {
        let host = Rc::clone(host);
        let key = member.to_owned();
        let closure_member = key.clone();
        insert(
            methods,
            "ControlState",
            &key,
            lua.create_function(
                move |_, (this, name, args): (AnyUserData, String, MultiValue)| {
                    let instance = receiver(&this, "ControlState", &closure_member)?;
                    let values: Vec<Value> = args.into_iter().collect();
                    let field = build(&values)?;
                    let mut store = control_state_store(&host, &instance, &closure_member);
                    if !store.fields.iter().any(|(existing, _)| existing == &name) {
                        store.fields.push((name, field.clone()));
                        store.previous.push(field.clone());
                        store.last_observed.push(field.clone());
                        store.current.push(field);
                        set_control_state_store(&host, &instance, store);
                    }
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ControlState",
            "HasField",
            lua.create_function(move |_, (this, name): (AnyUserData, String)| {
                let instance = receiver(&this, "ControlState", "HasField")?;
                let store = control_state_store(&host, &instance, "HasField");
                Ok(store.fields.iter().any(|(existing, _)| existing == &name))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ControlState",
            "SetField",
            lua.create_function(
                move |_, (this, name, value): (AnyUserData, String, Value)| {
                    let instance = receiver(&this, "ControlState", "SetField")?;
                    let mut store = control_state_store(&host, &instance, "SetField");
                    let Some(index) = store
                        .fields
                        .iter()
                        .position(|(existing, _)| existing == &name)
                    else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "ControlState has no field called {name}"
                        )));
                    };
                    let schema = store.fields[index].1.clone();
                    let value = field_from_variant(&schema, &value)?;
                    store.previous = store.current.clone();
                    store.current[index] = value;
                    set_control_state_store(&host, &instance, store);
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ControlState",
            "UpdateFields",
            lua.create_function(move |_, (this, state): (AnyUserData, Table)| {
                let instance = receiver(&this, "ControlState", "UpdateFields")?;
                let mut store = control_state_store(&host, &instance, "UpdateFields");
                let previous = store.current.clone();
                for pair in state.pairs::<String, Value>() {
                    let (name, value) = pair?;
                    let Some(index) = store
                        .fields
                        .iter()
                        .position(|(existing, _)| existing == &name)
                    else {
                        continue;
                    };
                    let schema = store.fields[index].1.clone();
                    store.current[index] = field_from_variant(&schema, &value)?;
                }
                if store.current != previous {
                    store.previous = previous;
                }
                set_control_state_store(&host, &instance, store);
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ControlState",
            "GetState",
            lua.create_function(move |lua, (this, frame): (AnyUserData, Value)| {
                let instance = receiver(&this, "ControlState", "GetState")?;
                let frame = enum_number(&frame, "StateReferenceFrame", "GetState")?;
                let store = control_state_store(&host, &instance, "GetState");
                control_state_table(lua, &host, &store, frame)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ControlState",
            "GetChangedState",
            lua.create_function(
                move |lua, (this, prev, next): (AnyUserData, Value, Value)| {
                    let instance = receiver(&this, "ControlState", "GetChangedState")?;
                    let prev = enum_number(&prev, "StateReferenceFrame", "GetChangedState")?;
                    let next = enum_number(&next, "StateReferenceFrame", "GetChangedState")?;
                    let store = control_state_store(&host, &instance, "GetChangedState");
                    let left = store.values(prev).cloned().ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "GetChangedState: invalid reference frame".to_owned(),
                        )
                    })?;
                    let right = store.values(next).cloned().ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "GetChangedState: invalid reference frame".to_owned(),
                        )
                    })?;
                    let table = lua.create_table()?;
                    for (index, (name, _)) in store.fields.iter().enumerate() {
                        let left = left
                            .get(index)
                            .cloned()
                            .unwrap_or(ControlField::Bool(false));
                        let right = right
                            .get(index)
                            .cloned()
                            .unwrap_or(ControlField::Bool(false));
                        if left != right {
                            table.set(name.as_str(), field_value(lua, &host, &right)?)?;
                        }
                    }
                    Ok(table)
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ControlState",
            "GetReplicationWeight",
            lua.create_function(move |_, this: AnyUserData| {
                let instance = receiver(&this, "ControlState", "GetReplicationWeight")?;
                let store = control_state_store(&host, &instance, "GetReplicationWeight");
                // Every declared field contributes one unit of weight.
                Ok(store.fields.len() as f64)
            }),
        )?;
    }
    Ok(())
}

/// Reads an enum item as its numeric value.
fn enum_number(value: &Value, enum_name: &str, member: &str) -> mlua::Result<u32> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects an Enum.{enum_name}"
        )));
    };
    let item = userdata
        .borrow::<EnumItemData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects an Enum.{enum_name}")))?;
    if item.enum_name != enum_name {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects an Enum.{enum_name}"
        )));
    }
    Ok(item.value)
}

// ---------------------------------------------------------------------------
// Small service families
// ---------------------------------------------------------------------------

/// Registers the small service families whose local behaviour needs no
/// provider.
fn install_misc_services(
    _lua: &Lua,
    _host: &Rc<RefCell<HostState>>,
    _methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    Ok(())
}

// ---------------------------------------------------------------------------
// Path2D
// ---------------------------------------------------------------------------

/// The hard upper limit on a `Path2D`'s control points.
const PATH_MAX_CONTROL_POINTS: usize = 100;

/// The number of samples used per cubic segment for arc-length queries.
const PATH_SEGMENT_SAMPLES: usize = 64;

/// One control point in pixel space.
#[derive(Debug, Clone, Copy)]
struct PixelPoint {
    position: Vector2,
    tangent_in: Vector2,
    tangent_out: Vector2,
}

/// The control points of one `Path2D`, resolved to pixels.
fn path_points(host: &Rc<RefCell<HostState>>, instance: &Instance) -> Vec<Path2DControlPoint> {
    host.borrow()
        .engine
        .path_points
        .get(&instance.referent())
        .cloned()
        .unwrap_or_default()
}

/// Stores the control points of one `Path2D`.
fn set_path_points(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    points: Vec<Path2DControlPoint>,
) {
    host.borrow_mut()
        .engine
        .path_points
        .insert(instance.referent(), points);
}

/// The parent's absolute size used to resolve the path's `UDim2` values.
fn path_reference_size(instance: &Instance) -> Vector2 {
    instance
        .parent()
        .and_then(
            |parent| match parent.get_property_for_load("AbsoluteSize") {
                Some(Variant::Vector2(size)) => Some(size),
                _ => None,
            },
        )
        .unwrap_or(Vector2::new(0.0, 0.0))
}

/// Resolves one `UDim2` to pixels.
fn resolve_udim2(value: UDim2, reference: Vector2) -> Vector2 {
    Vector2::new(
        value.x.scale * reference.x + value.x.offset as f32,
        value.y.scale * reference.y + value.y.offset as f32,
    )
}

/// Resolves the stored control points against the parent's size.
fn pixel_points(instance: &Instance, points: &[Path2DControlPoint]) -> Vec<PixelPoint> {
    let reference = path_reference_size(instance);
    points
        .iter()
        .map(|point| PixelPoint {
            position: resolve_udim2(point.position, reference),
            tangent_in: resolve_udim2(point.tangent_in, reference),
            tangent_out: resolve_udim2(point.tangent_out, reference),
        })
        .collect()
}

/// One cubic segment in pixels.
#[derive(Debug, Clone, Copy)]
struct Cubic {
    p0: Vector2,
    p1: Vector2,
    p2: Vector2,
    p3: Vector2,
}

impl Cubic {
    /// Evaluates the cubic at `t`.
    fn position(self, t: f32) -> Vector2 {
        let u = 1.0 - t;
        let a = u * u * u;
        let b = 3.0 * u * u * t;
        let c = 3.0 * u * t * t;
        let d = t * t * t;
        Vector2::new(
            a * self.p0.x + b * self.p1.x + c * self.p2.x + d * self.p3.x,
            a * self.p0.y + b * self.p1.y + c * self.p2.y + d * self.p3.y,
        )
    }

    /// Evaluates the derivative at `t`.
    fn tangent(self, t: f32) -> Vector2 {
        let u = 1.0 - t;
        let a = 3.0 * u * u;
        let b = 6.0 * u * t;
        let c = 3.0 * t * t;
        Vector2::new(
            a * (self.p1.x - self.p0.x) + b * (self.p2.x - self.p1.x) + c * (self.p3.x - self.p2.x),
            a * (self.p1.y - self.p0.y) + b * (self.p2.y - self.p1.y) + c * (self.p3.y - self.p2.y),
        )
    }
}

/// The cubic segments of one path, honouring `Closed`.
fn path_segments(instance: &Instance, points: &[PixelPoint]) -> Vec<Cubic> {
    let closed =
        matches!(instance.get_property("Closed"), Some(Variant::Bool(true))) && points.len() >= 3;
    if points.len() < 2 {
        return Vec::new();
    }
    let mut segments = Vec::with_capacity(points.len());
    for pair in points.windows(2) {
        segments.push(Cubic {
            p0: pair[0].position,
            p1: Vector2::new(
                pair[0].position.x + pair[0].tangent_out.x,
                pair[0].position.y + pair[0].tangent_out.y,
            ),
            p2: Vector2::new(
                pair[1].position.x + pair[1].tangent_in.x,
                pair[1].position.y + pair[1].tangent_in.y,
            ),
            p3: pair[1].position,
        });
    }
    if closed {
        let first = points[0];
        let last = points[points.len() - 1];
        segments.push(Cubic {
            p0: last.position,
            p1: Vector2::new(
                last.position.x + last.tangent_out.x,
                last.position.y + last.tangent_out.y,
            ),
            p2: Vector2::new(
                first.position.x + first.tangent_in.x,
                first.position.y + first.tangent_in.y,
            ),
            p3: first.position,
        });
    }
    segments
}

/// Maps a curve parameter in `[0, 1]` onto one segment and a local parameter.
fn segment_at(segments: &[Cubic], t: f32) -> Option<(Cubic, f32)> {
    if segments.is_empty() {
        return None;
    }
    let t = t.clamp(0.0, 1.0);
    let scaled = t * segments.len() as f32;
    let index = (scaled.floor() as usize).min(segments.len() - 1);
    let local = if t >= 1.0 { 1.0 } else { scaled - index as f32 };
    Some((segments[index], local))
}

/// The cumulative arc-length table of one segment.
fn segment_lengths(segment: Cubic) -> [f32; PATH_SEGMENT_SAMPLES + 1] {
    let mut lengths = [0.0_f32; PATH_SEGMENT_SAMPLES + 1];
    let mut previous = segment.position(0.0);
    for step in 1..=PATH_SEGMENT_SAMPLES {
        let t = step as f32 / PATH_SEGMENT_SAMPLES as f32;
        let current = segment.position(t);
        let dx = current.x - previous.x;
        let dy = current.y - previous.y;
        lengths[step] = lengths[step - 1] + (dx * dx + dy * dy).sqrt();
        previous = current;
    }
    lengths
}

/// The arc length of one segment up to parameter `t`, by Simpson's rule.
fn simpson_length(segment: Cubic, t: f32) -> f32 {
    const STEPS: usize = 32;
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    let step = t / STEPS as f32;
    let mut sum = segment.tangent(0.0).magnitude() + segment.tangent(t).magnitude();
    for index in 1..STEPS {
        let weight = if index % 2 == 0 { 2.0 } else { 4.0 };
        sum += weight * segment.tangent(index as f32 * step).magnitude();
    }
    sum * step / 3.0
}

/// The total length of one segment.
fn segment_length(segment: Cubic) -> f32 {
    simpson_length(segment, 1.0)
}

/// Evaluates a path at a curve parameter.
fn curve_position(segments: &[Cubic], t: f32) -> Option<Vector2> {
    segment_at(segments, t).map(|(segment, local)| segment.position(local))
}

/// Evaluates a path's derivative at a curve parameter.
fn curve_tangent(segments: &[Cubic], t: f32) -> Option<Vector2> {
    segment_at(segments, t).map(|(segment, local)| segment.tangent(local))
}

/// Maps an arc-length parameter `[0, 1]` to the curve parameter.
fn arc_length_parameter(segments: &[Cubic], t: f32) -> Option<f32> {
    if segments.is_empty() {
        return None;
    }
    let mut cumulative: Vec<f32> = Vec::with_capacity(segments.len());
    let mut total = 0.0_f32;
    for segment in segments {
        total += segment_length(*segment);
        cumulative.push(total);
    }
    if total <= f32::EPSILON {
        return Some(t.clamp(0.0, 1.0));
    }
    let target = t.clamp(0.0, 1.0) * total;
    let mut start = 0.0_f32;
    for (index, end) in cumulative.iter().enumerate() {
        if target <= *end || index + 1 == segments.len() {
            let lengths = segment_lengths(segments[index]);
            let local_length = (target - start).clamp(0.0, *end - start);
            let mut low = 0usize;
            let mut high = PATH_SEGMENT_SAMPLES;
            while low < high {
                let middle = (low + high) / 2;
                if lengths[middle] < local_length {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            let upper = low.min(PATH_SEGMENT_SAMPLES);
            let lower = upper.saturating_sub(1);
            let span = lengths[upper] - lengths[lower];
            let fraction = if span > 0.0 {
                (local_length - lengths[lower]) / span
            } else {
                0.0
            };
            let mut local = (lower as f32 + fraction) / PATH_SEGMENT_SAMPLES as f32;
            // Refine the sample-table estimate so a half-length query lands on
            // the exact position rather than one pixel below it.
            for _ in 0..4 {
                let length = simpson_length(segments[index], local);
                let speed = segments[index].tangent(local).magnitude();
                if speed <= f32::EPSILON {
                    break;
                }
                let correction = (local_length - length) / speed;
                local = (local + correction).clamp(0.0, 1.0);
            }
            return Some((index as f32 + local) / segments.len() as f32);
        }
        start = *end;
    }
    Some(1.0)
}

/// Reads one `Path2DControlPoint` argument.
fn path_point_arg(value: &Value) -> mlua::Result<Path2DControlPoint> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(
            "expected a Path2DControlPoint".to_owned(),
        ));
    };
    userdata
        .borrow::<crate::datatypes::LuaType<Path2DControlPoint>>()
        .map(|value| value.0)
        .map_err(|_| mlua::Error::RuntimeError("expected a Path2DControlPoint".to_owned()))
}

/// Builds the userdata of one `Path2DControlPoint`.
fn path_point_value(lua: &Lua, point: Path2DControlPoint) -> mlua::Result<Value> {
    crate::datatypes::create_userdata(lua, point).map(Value::UserData)
}

/// The documented `UDim2` result of a position query.
fn position_udim2(position: Vector2) -> UDim2 {
    UDim2::new(0.0, position.x, 0.0, position.y)
}

/// Emits the `ControlPointChanged` event of one `Path2D`.
fn fire_path_changed(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
) -> mlua::Result<()> {
    signal_api::fire_named(
        lua,
        host,
        instance.referent(),
        "ControlPointChanged",
        Vec::new(),
    )
    .map_err(mlua::Error::from)
}

/// Registers the `Path2D` members.
fn install_path(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "GetMaxControlPoints",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "Path2D", "GetMaxControlPoints")?;
                let _ = &host;
                Ok(PATH_MAX_CONTROL_POINTS as i64)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "GetControlPoints",
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = receiver(&this, "Path2D", "GetControlPoints")?;
                let points = path_points(&host, &instance);
                let table = lua.create_table()?;
                for (index, point) in points.into_iter().enumerate() {
                    table.raw_set(index + 1, path_point_value(lua, point)?)?;
                }
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "GetControlPoint",
            lua.create_function(move |lua, (this, index): (AnyUserData, i64)| {
                let instance = receiver(&this, "Path2D", "GetControlPoint")?;
                let points = path_points(&host, &instance);
                if index < 1 || index as usize > points.len() {
                    return Err(mlua::Error::RuntimeError(format!(
                        "GetControlPoint: index {index} is out of bounds"
                    )));
                }
                path_point_value(lua, points[index as usize - 1])
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "SetControlPoints",
            lua.create_function(move |lua, (this, points): (AnyUserData, Table)| {
                let instance = receiver(&this, "Path2D", "SetControlPoints")?;
                let mut converted = Vec::new();
                for value in points.sequence_values::<Value>() {
                    converted.push(path_point_arg(&value?)?);
                    if converted.len() > PATH_MAX_CONTROL_POINTS {
                        return Err(mlua::Error::RuntimeError(format!(
                            "SetControlPoints: a Path2D cannot hold more than {PATH_MAX_CONTROL_POINTS} control points"
                        )));
                    }
                }
                set_path_points(&host, &instance, converted);
                fire_path_changed(lua, &host, &instance)?;
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "InsertControlPoint",
            lua.create_function(
                move |lua, (this, index, point): (AnyUserData, i64, Value)| {
                    let instance = receiver(&this, "Path2D", "InsertControlPoint")?;
                    let point = path_point_arg(&point)?;
                    let mut points = path_points(&host, &instance);
                    if points.len() >= PATH_MAX_CONTROL_POINTS {
                        return Err(mlua::Error::RuntimeError(format!(
                            "InsertControlPoint: a Path2D cannot hold more than {PATH_MAX_CONTROL_POINTS} control points"
                        )));
                    }
                    if index < 1 || index as usize > points.len() + 1 {
                        return Err(mlua::Error::RuntimeError(format!(
                            "InsertControlPoint: index {index} is out of bounds"
                        )));
                    }
                    points.insert(index as usize - 1, point);
                    set_path_points(&host, &instance, points);
                    fire_path_changed(lua, &host, &instance)?;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "RemoveControlPoint",
            lua.create_function(move |lua, (this, index): (AnyUserData, i64)| {
                let instance = receiver(&this, "Path2D", "RemoveControlPoint")?;
                let mut points = path_points(&host, &instance);
                if index < 1 || index as usize > points.len() {
                    return Err(mlua::Error::RuntimeError(format!(
                        "RemoveControlPoint: index {index} is out of bounds"
                    )));
                }
                points.remove(index as usize - 1);
                set_path_points(&host, &instance, points);
                fire_path_changed(lua, &host, &instance)?;
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "UpdateControlPoint",
            lua.create_function(
                move |lua, (this, index, point): (AnyUserData, i64, Value)| {
                    let instance = receiver(&this, "Path2D", "UpdateControlPoint")?;
                    let point = path_point_arg(&point)?;
                    let mut points = path_points(&host, &instance);
                    if index < 1 || index as usize > points.len() {
                        return Err(mlua::Error::RuntimeError(format!(
                            "UpdateControlPoint: index {index} is out of bounds"
                        )));
                    }
                    points[index as usize - 1] = point;
                    set_path_points(&host, &instance, points);
                    fire_path_changed(lua, &host, &instance)?;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "GetLength",
            lua.create_function(move |_, this: AnyUserData| {
                let instance = receiver(&this, "Path2D", "GetLength")?;
                let points = pixel_points(&instance, &path_points(&host, &instance));
                let segments = path_segments(&instance, &points);
                Ok(segments
                    .iter()
                    .map(|segment| segment_length(*segment))
                    .sum::<f32>())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "GetBoundingRect",
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = receiver(&this, "Path2D", "GetBoundingRect")?;
                let points = pixel_points(&instance, &path_points(&host, &instance));
                let segments = path_segments(&instance, &points);
                let thickness = match instance.get_property("Thickness") {
                    Some(Variant::Float32(value)) => value,
                    Some(Variant::Float64(value)) => value as f32,
                    _ => 1.0,
                };
                let half = thickness * 0.5;
                let mut min = Vector2::new(f32::INFINITY, f32::INFINITY);
                let mut max = Vector2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
                for segment in &segments {
                    for step in 0..=PATH_SEGMENT_SAMPLES {
                        let position = segment.position(step as f32 / PATH_SEGMENT_SAMPLES as f32);
                        min.x = min.x.min(position.x);
                        min.y = min.y.min(position.y);
                        max.x = max.x.max(position.x);
                        max.y = max.y.max(position.y);
                    }
                }
                if !min.x.is_finite() {
                    min = Vector2::new(0.0, 0.0);
                    max = Vector2::new(0.0, 0.0);
                }
                let rect = Rect::new(
                    Vector2::new(min.x - half, min.y - half),
                    Vector2::new(max.x + half, max.y + half),
                );
                variant_to_lua(lua, &host, &Variant::Rect(rect)).map_err(mlua::Error::from)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "GetPositionOnCurve",
            lua.create_function(move |lua, (this, t): (AnyUserData, f32)| {
                let instance = receiver(&this, "Path2D", "GetPositionOnCurve")?;
                let points = pixel_points(&instance, &path_points(&host, &instance));
                let segments = path_segments(&instance, &points);
                let position = curve_position(&segments, t).ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "GetPositionOnCurve needs at least two control points".to_owned(),
                    )
                })?;
                variant_to_lua(lua, &host, &Variant::UDim2(position_udim2(position)))
                    .map_err(mlua::Error::from)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "GetPositionOnCurveArcLength",
            lua.create_function(move |lua, (this, t): (AnyUserData, f32)| {
                let instance = receiver(&this, "Path2D", "GetPositionOnCurveArcLength")?;
                let points = pixel_points(&instance, &path_points(&host, &instance));
                let segments = path_segments(&instance, &points);
                let parameter = arc_length_parameter(&segments, t).ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "GetPositionOnCurveArcLength needs at least two control points".to_owned(),
                    )
                })?;
                let position =
                    curve_position(&segments, parameter).unwrap_or(Vector2::new(0.0, 0.0));
                variant_to_lua(lua, &host, &Variant::UDim2(position_udim2(position)))
                    .map_err(mlua::Error::from)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "GetTangentOnCurve",
            lua.create_function(move |lua, (this, t): (AnyUserData, f32)| {
                let instance = receiver(&this, "Path2D", "GetTangentOnCurve")?;
                let points = pixel_points(&instance, &path_points(&host, &instance));
                let segments = path_segments(&instance, &points);
                let tangent = curve_tangent(&segments, t).ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "GetTangentOnCurve needs at least two control points".to_owned(),
                    )
                })?;
                variant_to_lua(lua, &host, &Variant::Vector2(tangent)).map_err(mlua::Error::from)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Path2D",
            "GetTangentOnCurveArcLength",
            lua.create_function(move |lua, (this, t): (AnyUserData, f32)| {
                let instance = receiver(&this, "Path2D", "GetTangentOnCurveArcLength")?;
                let points = pixel_points(&instance, &path_points(&host, &instance));
                let segments = path_segments(&instance, &points);
                let parameter = arc_length_parameter(&segments, t).ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "GetTangentOnCurveArcLength needs at least two control points".to_owned(),
                    )
                })?;
                let tangent = curve_tangent(&segments, parameter).unwrap_or(Vector2::new(0.0, 0.0));
                variant_to_lua(lua, &host, &Variant::Vector2(tangent)).map_err(mlua::Error::from)
            }),
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// LogService and Logger
// ---------------------------------------------------------------------------

/// The maximum number of `LogService` history entries.
const LOG_HISTORY_LIMIT: usize = 512;

/// The numeric `MessageType` of a `print` line.
const MESSAGE_OUTPUT: u32 = 0;
/// The numeric `MessageType` of an `Info` line.
const MESSAGE_INFO: u32 = 1;
/// The numeric `MessageType` of a warning.
const MESSAGE_WARNING: u32 = 2;
/// The numeric `MessageType` of an error.
const MESSAGE_ERROR: u32 = 3;

/// The `MessageType` item name of one numeric level.
fn message_type_name(value: u32) -> &'static str {
    match value {
        MESSAGE_INFO => "MessageInfo",
        MESSAGE_WARNING => "MessageWarning",
        MESSAGE_ERROR => "MessageError",
        _ => "MessageOutput",
    }
}

/// Converts one context value to its stored form.
///
/// Instances become their full path, functions become `"<function>"` and
/// every other non-primitive value becomes its `tostring` representation, as
/// the service reference documents.
fn context_value(lua: &Lua, host: &Rc<RefCell<HostState>>, value: &Value) -> mlua::Result<Value> {
    match value {
        Value::Nil | Value::Boolean(_) | Value::Integer(_) | Value::Number(_) => Ok(value.clone()),
        Value::String(_) => Ok(value.clone()),
        Value::UserData(userdata) => {
            if let Ok(data) = userdata.borrow::<InstanceData>() {
                return Ok(Value::String(
                    lua.create_string(data.instance.get_full_name())?,
                ));
            }
            Ok(Value::String(lua.create_string(value.to_string()?)?))
        }
        Value::Function(_) => Ok(Value::String(lua.create_string("<function>")?)),
        _ => {
            let _ = host;
            Ok(Value::String(lua.create_string(value.to_string()?)?))
        }
    }
}

/// Normalizes a context table for storage.
fn normalize_context(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    context: Option<&Table>,
) -> mlua::Result<Option<Table>> {
    let Some(context) = context else {
        return Ok(None);
    };
    let normalized = lua.create_table()?;
    for pair in context.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        let key = match key {
            Value::String(key) => key,
            other => lua.create_string(other.to_string()?)?,
        };
        // An explicit string key takes precedence over a converted numeric
        // key with the same text.
        if normalized.contains_key(key.clone())? {
            continue;
        }
        normalized.set(key, context_value(lua, host, &value)?)?;
    }
    Ok(Some(normalized))
}

/// Renders `{key}` template placeholders from a context table.
fn render_message(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    message: &str,
    context: Option<&Table>,
) -> mlua::Result<String> {
    let mut rendered = String::with_capacity(message.len());
    let mut characters = message.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '{' if characters.peek() == Some(&'{') => {
                characters.next();
                rendered.push('{');
            }
            '}' if characters.peek() == Some(&'}') => {
                characters.next();
                rendered.push('}');
            }
            '{' => {
                let mut key = String::new();
                let mut closed = false;
                for character in characters.by_ref() {
                    if character == '}' {
                        closed = true;
                        break;
                    }
                    key.push(character);
                }
                if !closed {
                    rendered.push('{');
                    rendered.push_str(&key);
                    continue;
                }
                let Some(context) = context else {
                    rendered.push('{');
                    rendered.push_str(&key);
                    rendered.push('}');
                    continue;
                };
                let value: Value = context.get(key.as_str())?;
                if matches!(value, Value::Nil) {
                    rendered.push('{');
                    rendered.push_str(&key);
                    rendered.push('}');
                } else {
                    rendered.push_str(&context_value(lua, host, &value)?.to_string()?);
                }
            }
            other => rendered.push(other),
        }
    }
    Ok(rendered)
}

/// Fires `MessageOut` on `LogService` and every ancestor logger.
fn fire_message_out(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    rendered: &str,
    message_type: u32,
    context: Option<&Table>,
    logger: Option<&str>,
) -> mlua::Result<()> {
    if host.borrow().engine.in_message_out {
        return Ok(());
    }
    // A minimal fixture host may not carry the reflected enum database; then
    // there is no `Enum.MessageType` item to pass and no listener can exist.
    if host.borrow().metadata.enum_items("MessageType").is_none() {
        return Ok(());
    }
    host.borrow_mut().engine.in_message_out = true;
    let result = (|| {
        let enum_item = enum_value(lua, host, "MessageType", message_type_name(message_type))?;
        let context_value = match context {
            Some(context) => Value::Table(context.clone()),
            None => Value::Nil,
        };
        let args = vec![
            Value::String(lua.create_string(rendered)?),
            enum_item,
            context_value,
        ];
        let data_model = host.borrow().data_model.clone();
        if let Ok(Some(service)) = data_model.get_service("LogService") {
            signal_api::fire_named(lua, host, service.referent(), "MessageOut", args.clone())
                .map_err(mlua::Error::from)?;
        }
        if let Some(path) = logger {
            let mut prefix = String::new();
            for segment in path.split('.') {
                if !prefix.is_empty() {
                    prefix.push('.');
                }
                prefix.push_str(segment);
                let referent = host.borrow().engine.loggers.get(&prefix).copied();
                if let Some(referent) = referent {
                    signal_api::fire_named(lua, host, referent, "MessageOut", args.clone())
                        .map_err(mlua::Error::from)?;
                }
            }
        }
        Ok(())
    })();
    host.borrow_mut().engine.in_message_out = false;
    result
}

/// Appends one entry to the log history and fires its `MessageOut` events.
fn push_log(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    rendered: String,
    message_type: u32,
    context: Option<Table>,
    logger: Option<String>,
) -> mlua::Result<()> {
    let timestamp = host.borrow().time;
    {
        let mut state = host.borrow_mut();
        state.engine.logs.push(LogEntry {
            message: rendered.clone(),
            message_type,
            timestamp,
            context: context.clone(),
            logger: logger.clone(),
        });
        if state.engine.logs.len() > LOG_HISTORY_LIMIT {
            let excess = state.engine.logs.len() - LOG_HISTORY_LIMIT;
            state.engine.logs.drain(..excess);
        }
    }
    fire_message_out(
        lua,
        host,
        &rendered,
        message_type,
        context.as_ref(),
        logger.as_deref(),
    )?;
    crate::host::flush(lua, host).map_err(mlua::Error::from)
}

/// Records one host `print` or `warn` line in the log history.
pub(crate) fn record_print(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    kind: crate::OutputKind,
    text: &str,
) -> mlua::Result<()> {
    let message_type = match kind {
        crate::OutputKind::Print => MESSAGE_OUTPUT,
        crate::OutputKind::Warn => MESSAGE_WARNING,
    };
    push_log(lua, host, text.to_owned(), message_type, None, None)
}

/// Records one `LogService` method call.
fn emit_log(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    message_type: u32,
    message: &str,
    context: Option<&Table>,
    logger: Option<&str>,
) -> mlua::Result<String> {
    let rendered = render_message(lua, host, message, context)?;
    let normalized = normalize_context(lua, host, context)?;
    let output = match message_type {
        MESSAGE_WARNING | MESSAGE_ERROR => crate::OutputKind::Warn,
        _ => crate::OutputKind::Print,
    };
    host.borrow_mut().output.push(crate::OutputRecord {
        kind: output,
        text: rendered.clone(),
    });
    push_log(
        lua,
        host,
        rendered.clone(),
        message_type,
        normalized,
        logger.map(str::to_owned),
    )?;
    Ok(rendered)
}

/// Creates or fetches one logger by full path.
fn create_logger(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    path: &str,
) -> mlua::Result<AnyUserData> {
    if let Some(referent) = host.borrow().engine.loggers.get(path).copied()
        && let Some(instance) = host.borrow().instance(referent)
    {
        return instance_api::instance_value(lua, host, &instance).map_err(mlua::Error::from);
    }
    let instance = new_instance_instance(host, "Logger")?;
    let segment = path.rsplit('.').next().unwrap_or(path);
    instance
        .set_name(segment)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    instance
        .load_property("FullPath", Variant::String(path.to_owned()))
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    host.borrow_mut()
        .engine
        .loggers
        .insert(path.to_owned(), instance.referent());
    host.borrow_mut()
        .engine
        .logger_paths
        .insert(instance.referent(), path.to_owned());
    instance_api::instance_value(lua, host, &instance).map_err(mlua::Error::from)
}

/// Creates one engine-owned instance without needing a Lua state.
fn new_instance_instance(host: &Rc<RefCell<HostState>>, class: &str) -> mlua::Result<Instance> {
    host.borrow()
        .dom
        .create_for_load(class)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))
}

/// The full path of one logger receiver.
fn logger_path(host: &Rc<RefCell<HostState>>, instance: &Instance) -> String {
    host.borrow()
        .engine
        .logger_paths
        .get(&instance.referent())
        .cloned()
        .unwrap_or_else(|| string_property(instance, "FullPath"))
}

/// Validates a logger path segment.
fn validate_logger_name(name: &str) -> mlua::Result<()> {
    if name.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "GetLogger: the logger name must not be empty".to_owned(),
        ));
    }
    if name.contains('.') {
        return Err(mlua::Error::RuntimeError(
            "GetLogger: a logger name must not contain '.'".to_owned(),
        ));
    }
    if name.chars().any(char::is_control) {
        return Err(mlua::Error::RuntimeError(
            "GetLogger: a logger name must not contain control characters".to_owned(),
        ));
    }
    Ok(())
}

/// Registers the `LogService` and `Logger` members.
fn install_logging(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    // The structured error closure runs entirely in Lua, so `pcall` receives
    // the documented error table rather than a flattened message.
    let render = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (message, context): (String, Option<Table>)| {
            render_message(lua, &host, &message, context.as_ref())
        })?
    };
    let structured: Function = lua
        .load(
            r#"
return function(render, record)
    return function(_, message, context)
        local rendered = render(message, context)
        record(rendered, context)
        local trace = debug.traceback("", 2)
        local error_value = {
            message = rendered,
            template = message,
            context = context,
            stack = trace,
        }
        error(setmetatable(error_value, {
            __tostring = function(self) return self.message end,
        }), 0)
    end
end
"#,
        )
        .eval()?;
    let record = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (message, context): (String, Option<Table>)| {
            let normalized = normalize_context(lua, &host, context.as_ref())?;
            let timestamp = host.borrow().time;
            {
                let mut state = host.borrow_mut();
                state.engine.logs.push(LogEntry {
                    message: message.clone(),
                    message_type: MESSAGE_ERROR,
                    timestamp,
                    context: normalized.clone(),
                    logger: None,
                });
                if state.engine.logs.len() > LOG_HISTORY_LIMIT {
                    let excess = state.engine.logs.len() - LOG_HISTORY_LIMIT;
                    state.engine.logs.drain(..excess);
                }
                state.output.push(crate::OutputRecord {
                    kind: crate::OutputKind::Warn,
                    text: message.clone(),
                });
            }
            fire_message_out(
                lua,
                &host,
                &message,
                MESSAGE_ERROR,
                normalized.as_ref(),
                None,
            )
        })?
    };
    let error_function: Function = structured.call::<Function>((render, record))?;
    insert(methods, "LogService", "Error", Ok(error_function))?;

    let log_function: Function = lua
        .load(
            r#"
return function(record, record_error)
    return function(_, message_type, message, context)
        if message_type == Enum.MessageType.MessageError then
            record_error(message, context)
        end
        record(message_type, message, context)
    end
end
"#,
        )
        .eval()?;
    let generic_record = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua, (_message_type, message, context): (Value, String, Option<Table>)| {
                let message_type = match &_message_type {
                    Value::UserData(userdata) => userdata
                        .borrow::<EnumItemData>()
                        .map(|item| item.value)
                        .unwrap_or(MESSAGE_OUTPUT),
                    _ => MESSAGE_OUTPUT,
                };
                emit_log(lua, &host, message_type, &message, context.as_ref(), None)?;
                Ok(())
            },
        )?
    };
    let error_record = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (message, context): (String, Option<Table>)| {
            emit_log(lua, &host, MESSAGE_ERROR, &message, context.as_ref(), None)?;
            Ok(())
        })?
    };
    let log_method: Function = log_function.call::<Function>((generic_record, error_record))?;
    insert(methods, "LogService", "Log", Ok(log_method))?;

    let simple = [
        ("Output", MESSAGE_OUTPUT),
        ("Info", MESSAGE_INFO),
        ("Warn", MESSAGE_WARNING),
    ];
    for (member, message_type) in simple {
        let host = Rc::clone(host);
        insert(
            methods,
            "LogService",
            member,
            lua.create_function(
                move |lua, (this, message, context): (AnyUserData, String, Option<Table>)| {
                    receiver(&this, "LogService", member)?;
                    emit_log(lua, &host, message_type, &message, context.as_ref(), None)?;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "LogService",
            "ClearOutput",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "LogService", "ClearOutput")?;
                host.borrow_mut().engine.logs.clear();
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "LogService",
            "GetLogHistory",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "LogService", "GetLogHistory")?;
                let entries = host.borrow().engine.logs.clone();
                let table = lua.create_table()?;
                for (index, entry) in entries.into_iter().enumerate() {
                    let item = lua.create_table()?;
                    item.set("message", entry.message)?;
                    item.set(
                        "messageType",
                        enum_value(
                            lua,
                            &host,
                            "MessageType",
                            message_type_name(entry.message_type),
                        )?,
                    )?;
                    item.set("timestamp", entry.timestamp)?;
                    if let Some(context) = entry.context {
                        item.set("context", context)?;
                    }
                    if let Some(logger) = entry.logger {
                        item.set("logger", logger)?;
                    }
                    table.raw_set(index + 1, item)?;
                }
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "LogService",
            "GetLogHistoryAsync",
            lua.create_function(move |_, (this, _user): (AnyUserData, Value)| -> mlua::Result<Value> {
                receiver(&this, "LogService", "GetLogHistoryAsync")?;
                let _ = &host;
                Err(mlua::Error::RuntimeError(
                    "LogService:GetLogHistoryAsync is only available from a Team Test participant's client"
                        .to_owned(),
                ))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "LogService",
            "GetLogger",
            lua.create_function(move |lua, (this, name): (AnyUserData, String)| {
                receiver(&this, "LogService", "GetLogger")?;
                validate_logger_name(&name)?;
                if !host.borrow().engine.loggers.contains_key(&name)
                    && host.borrow().engine.loggers.len() >= 256
                {
                    return Err(mlua::Error::RuntimeError(
                        "GetLogger: the maximum number of live loggers has been reached".to_owned(),
                    ));
                }
                create_logger(lua, &host, &name)
            }),
        )?;
    }
    for (member, message_type) in simple {
        let host = Rc::clone(host);
        insert(
            methods,
            "Logger",
            member,
            lua.create_function(
                move |lua, (this, message, context): (AnyUserData, String, Option<Table>)| {
                    let instance = receiver(&this, "Logger", member)?;
                    let path = logger_path(&host, &instance);
                    emit_log(
                        lua,
                        &host,
                        message_type,
                        &message,
                        context.as_ref(),
                        Some(&path),
                    )?;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Logger",
            "Error",
            lua.create_function(
                move |lua, (this, message, context): (AnyUserData, String, Option<Table>)| {
                    let instance = receiver(&this, "Logger", "Error")?;
                    let path = logger_path(&host, &instance);
                    emit_log(
                        lua,
                        &host,
                        MESSAGE_ERROR,
                        &message,
                        context.as_ref(),
                        Some(&path),
                    )?;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Logger",
            "Log",
            lua.create_function(
                move |lua,
                      (this, message_type, message, context): (
                    AnyUserData,
                    Value,
                    String,
                    Option<Table>,
                )| {
                    let instance = receiver(&this, "Logger", "Log")?;
                    let message_type = match &message_type {
                        Value::UserData(userdata) => userdata
                            .borrow::<EnumItemData>()
                            .map(|item| item.value)
                            .unwrap_or(MESSAGE_OUTPUT),
                        _ => {
                            return Err(mlua::Error::RuntimeError(
                                "Log expects an Enum.MessageType".to_owned(),
                            ));
                        }
                    };
                    let path = logger_path(&host, &instance);
                    emit_log(
                        lua,
                        &host,
                        message_type,
                        &message,
                        context.as_ref(),
                        Some(&path),
                    )?;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "Logger",
            "GetLogger",
            lua.create_function(move |lua, (this, name): (AnyUserData, String)| {
                let instance = receiver(&this, "Logger", "GetLogger")?;
                validate_logger_name(&name)?;
                let path = format!("{}.{}", logger_path(&host, &instance), name);
                if !host.borrow().engine.loggers.contains_key(&path)
                    && host.borrow().engine.loggers.len() >= 256
                {
                    return Err(mlua::Error::RuntimeError(
                        "GetLogger: the maximum number of live loggers has been reached".to_owned(),
                    ));
                }
                create_logger(lua, &host, &path)
            }),
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// AnimationClipProvider and KeyframeSequenceProvider
// ---------------------------------------------------------------------------

/// Reads a content argument as its canonical string.
fn content_text(value: &Value) -> mlua::Result<String> {
    match value {
        Value::String(text) => Ok(text.to_str()?.to_owned()),
        Value::UserData(userdata) => {
            if let Ok(content) =
                userdata.borrow::<crate::datatypes::LuaType<rbx_variant::Content>>()
            {
                return Ok(match &content.0 {
                    rbx_variant::Content::None => String::new(),
                    rbx_variant::Content::Uri(uri) => uri.clone(),
                    rbx_variant::Content::Object(referent) => format!("rbxasset://{referent:?}"),
                });
            }
            if let Ok(data) = userdata.borrow::<InstanceData>() {
                return Ok(data.instance.get_full_name());
            }
            Ok(String::new())
        }
        _ => Err(mlua::Error::RuntimeError("expected Content".to_owned())),
    }
}

/// Registers one animation or keyframe content id.
fn register_content(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    active: bool,
    keyframes: bool,
) -> String {
    let mut state = host.borrow_mut();
    let index = state.engine.next_animation_registration;
    state.engine.next_animation_registration += 1;
    let id = if active {
        format!("active://{index}")
    } else if keyframes {
        format!("rbxasset://keyframes/{index}")
    } else {
        format!("rbxasset://animations/{index}")
    };
    let table = if keyframes {
        &mut state.engine.registered_keyframes
    } else {
        &mut state.engine.registered_animations
    };
    table.insert(id.clone(), instance.referent());
    id
}

/// Fires the animated-image clip change signal for one content key.
fn fire_animated_clips_changed(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    service: &Instance,
    content: &str,
) -> mlua::Result<()> {
    let names: Vec<String> = host
        .borrow()
        .engine
        .animated_clips
        .get(content)
        .map(|clips| clips.keys().cloned().collect())
        .unwrap_or_default();
    let table = lua.create_table()?;
    for (index, name) in names.iter().enumerate() {
        table.raw_set(index + 1, name.as_str())?;
    }
    signal_api::fire_named(
        lua,
        host,
        service.referent(),
        &format!("AnimatedImageClipsChanged:{content}"),
        vec![Value::Table(table)],
    )
    .map_err(mlua::Error::from)
}

/// Reads an animated-image clip frame list.
fn clip_frames(value: &Value) -> mlua::Result<Vec<(String, f64)>> {
    let Value::Table(frames) = value else {
        return Err(mlua::Error::RuntimeError(
            "frames must be an array of {FrameName, Duration}".to_owned(),
        ));
    };
    let mut converted = Vec::new();
    for item in frames.clone().sequence_values::<Table>() {
        let item = item?;
        let name: String = item.get("FrameName")?;
        let duration: f64 = item.get("Duration")?;
        converted.push((name, duration));
    }
    Ok(converted)
}

/// Registers the animation and keyframe provider members.
fn install_animation_providers(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    for (class, keyframes, member) in [
        ("AnimationClipProvider", false, "RegisterAnimationClip"),
        (
            "AnimationClipProvider",
            false,
            "RegisterActiveAnimationClip",
        ),
        ("KeyframeSequenceProvider", true, "RegisterKeyframeSequence"),
        (
            "KeyframeSequenceProvider",
            true,
            "RegisterActiveKeyframeSequence",
        ),
    ] {
        let host = Rc::clone(host);
        let active = member.starts_with("RegisterActive");
        let member: &'static str = match (class, member) {
            ("AnimationClipProvider", "RegisterAnimationClip") => "RegisterAnimationClip",
            ("AnimationClipProvider", _) => "RegisterActiveAnimationClip",
            ("KeyframeSequenceProvider", "RegisterKeyframeSequence") => "RegisterKeyframeSequence",
            _ => "RegisterActiveKeyframeSequence",
        };
        insert(
            methods,
            class,
            member,
            lua.create_function(move |_, (this, instance): (AnyUserData, Value)| {
                let _ = receiver(&this, class, member)?;
                let Value::UserData(userdata) = instance else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "{member} expects an AnimationClip"
                    )));
                };
                let data = userdata.borrow::<InstanceData>()?;
                let expected = if keyframes {
                    "KeyframeSequence"
                } else {
                    "AnimationClip"
                };
                let metadata = host.borrow().metadata.clone();
                if !crate::host::is_a(metadata.as_ref(), data.instance.class_name(), expected) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "{member} expects a {expected}"
                    )));
                }
                Ok(register_content(&host, &data.instance, active, keyframes))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "KeyframeSequenceProvider",
            "GetKeyframeSequenceAsync",
            lua.create_function(move |lua, (this, asset_id): (AnyUserData, String)| {
                receiver(
                    &this,
                    "KeyframeSequenceProvider",
                    "GetKeyframeSequenceAsync",
                )?;
                let referent = host
                    .borrow()
                    .engine
                    .registered_keyframes
                    .get(&asset_id)
                    .copied();
                let Some(referent) = referent else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "GetKeyframeSequenceAsync: {asset_id} is not loaded in this session"
                    )));
                };
                let instance = host.borrow().instance(referent).ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "GetKeyframeSequenceAsync: the registered instance was destroyed"
                            .to_owned(),
                    )
                })?;
                instance_api::instance_value(lua, &host, &instance)
                    .map(Value::UserData)
                    .map_err(mlua::Error::from)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AnimationClipProvider",
            "GetAnimationClipAsync",
            lua.create_function(
                move |lua, (this, asset_id): (AnyUserData, String)| {
                    receiver(&this, "AnimationClipProvider", "GetAnimationClipAsync")?;
                    let referent = host
                        .borrow()
                        .engine
                        .registered_animations
                        .get(&asset_id)
                        .copied();
                    let Some(referent) = referent else {
                        return Err(mlua::Error::RuntimeError(format!(
                            "GetAnimationClipAsync: {asset_id} could not be loaded from the asset service"
                        )));
                    };
                    let instance = host.borrow().instance(referent).ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "GetAnimationClipAsync: the registered clip was destroyed".to_owned(),
                        )
                    })?;
                    instance_api::instance_value(lua, &host, &instance)
                        .map(Value::UserData)
                        .map_err(mlua::Error::from)
                },
            ),
        )?;
    }
    for (class, member) in [
        ("AnimationClipProvider", "GetAnimationClip"),
        ("AnimationClipProvider", "GetAnimationClipById"),
        ("AnimationClipProvider", "GetAnimations"),
        ("AnimationClipProvider", "GetAnimationsAsync"),
        ("AnimationClipProvider", "GetClipEvaluatorAsync"),
        ("KeyframeSequenceProvider", "GetAnimations"),
        ("KeyframeSequenceProvider", "GetAnimationsAsync"),
    ] {
        insert(
            methods,
            class,
            member,
            typed_error(
                lua,
                class,
                member,
                "the animation asset pipeline is not run by this host",
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AnimationClipProvider",
            "AddAnimatedImageClipAsync",
            lua.create_function(
                move |lua,
                      (this, content, clip_name, frames): (
                    AnyUserData,
                    Value,
                    String,
                    Value,
                )| {
                    let service = receiver(&this, "AnimationClipProvider", "AddAnimatedImageClipAsync")?;
                    let content = content_text(&content)?;
                    let frames = clip_frames(&frames)?;
                    host.borrow_mut()
                        .engine
                        .animated_clips
                        .entry(content.clone())
                        .or_default()
                        .insert(clip_name, frames);
                    fire_animated_clips_changed(lua, &host, &service, &content)?;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AnimationClipProvider",
            "GetAnimatedImageClipsAsync",
            lua.create_function(move |lua, (this, content): (AnyUserData, Value)| {
                receiver(&this, "AnimationClipProvider", "GetAnimatedImageClipsAsync")?;
                let content = content_text(&content)?;
                let names: Vec<String> = host
                    .borrow()
                    .engine
                    .animated_clips
                    .get(&content)
                    .map(|clips| clips.keys().cloned().collect())
                    .unwrap_or_default();
                let table = lua.create_table()?;
                for (index, name) in names.iter().enumerate() {
                    table.raw_set(index + 1, name.as_str())?;
                }
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AnimationClipProvider",
            "GetAnimatedImageClipFramesAsync",
            lua.create_function(
                move |lua, (this, content, clip_name): (AnyUserData, Value, String)| {
                    receiver(
                        &this,
                        "AnimationClipProvider",
                        "GetAnimatedImageClipFramesAsync",
                    )?;
                    let content = content_text(&content)?;
                    let frames = host
                        .borrow()
                        .engine
                        .animated_clips
                        .get(&content)
                        .and_then(|clips| clips.get(&clip_name).cloned())
                        .ok_or_else(|| {
                            mlua::Error::RuntimeError(format!(
                                "GetAnimatedImageClipFramesAsync: {content} has no clip called {clip_name}"
                            ))
                        })?;
                    let table = lua.create_table()?;
                    for (index, (name, duration)) in frames.into_iter().enumerate() {
                        let item = lua.create_table()?;
                        item.set("FrameName", name)?;
                        item.set("Duration", duration)?;
                        table.raw_set(index + 1, item)?;
                    }
                    Ok(table)
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AnimationClipProvider",
            "GetAnimatedImageFrameIndexAtTimeAsync",
            lua.create_function(
                move |_,
                      (this, content, clip_name, time): (
                    AnyUserData,
                    Value,
                    String,
                    f64,
                )| {
                    receiver(
                        &this,
                        "AnimationClipProvider",
                        "GetAnimatedImageFrameIndexAtTimeAsync",
                    )?;
                    let content = content_text(&content)?;
                    let frames = host
                        .borrow()
                        .engine
                        .animated_clips
                        .get(&content)
                        .and_then(|clips| clips.get(&clip_name).cloned())
                        .ok_or_else(|| {
                            mlua::Error::RuntimeError(format!(
                                "GetAnimatedImageFrameIndexAtTimeAsync: {content} has no clip called {clip_name}"
                            ))
                        })?;
                    if frames.is_empty() {
                        return Ok(0_i64);
                    }
                    let mut elapsed = 0.0;
                    let time = time.max(0.0);
                    for (index, (_, duration)) in frames.iter().enumerate() {
                        elapsed += duration.max(0.0);
                        if time < elapsed {
                            return Ok(index as i64 + 1);
                        }
                    }
                    Ok(frames.len() as i64)
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AnimationClipProvider",
            "GetAnimatedImageClipsChangedSignal",
            lua.create_function(move |lua, (this, content): (AnyUserData, Value)| {
                let service = receiver(
                    &this,
                    "AnimationClipProvider",
                    "GetAnimatedImageClipsChangedSignal",
                )?;
                let content = content_text(&content)?;
                let signal = signal_api::HostSignal::Named {
                    instance: service.referent(),
                    name: format!("AnimatedImageClipsChanged:{content}"),
                };
                signal_api::signal_value(lua, &host, signal)
                    .map(Value::UserData)
                    .map_err(mlua::Error::from)
            }),
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// FeatureMatchingService
// ---------------------------------------------------------------------------

/// Reads the feature dimension count from a schema table.
fn schema_dimensions(schema: &Table) -> usize {
    for key in ["FeatureCount", "DimensionCount", "Dimensions"] {
        if let Ok(Some(value)) = schema.get::<Option<i64>>(key) {
            return value.max(0) as usize;
        }
    }
    if let Ok(features) = schema.get::<Table>("Features") {
        return features.raw_len();
    }
    if let Ok(values) = schema.get::<Table>("Values") {
        return values.raw_len();
    }
    0
}

/// Registers the feature-matching classes.
fn install_feature_matching(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingService",
            "CreateSearchParams",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "FeatureMatchingService", "CreateSearchParams")?;
                new_instance(lua, &host, "FeatureSearchParams").map(Value::UserData)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingService",
            "CreateTable",
            lua.create_function(
                move |lua,
                      (this, schema, raw, _offset, _scale, metadata): (
                    AnyUserData,
                    Table,
                    Value,
                    Option<Value>,
                    Option<Value>,
                    Option<Table>,
                )| {
                    receiver(&this, "FeatureMatchingService", "CreateTable")?;
                    let dimensions = schema_dimensions(&schema);
                    let mut rows = 0usize;
                    if let Value::Buffer(buffer) = raw {
                        let bytes = buffer.len();
                        if dimensions > 0 {
                            rows = bytes / (dimensions * 4);
                        } else {
                            rows = bytes / 4;
                        }
                    }
                    if let Some(metadata) = metadata {
                        let _ = metadata;
                    }
                    let instance = new_instance(lua, &host, "FeatureMatchingTable")?;
                    let data = FeatureTableData {
                        dimensions,
                        schema: Some(schema),
                        rows,
                    };
                    host.borrow_mut()
                        .engine
                        .feature_tables
                        .insert(instance.borrow::<InstanceData>()?.instance.referent(), data);
                    Ok(Value::UserData(instance))
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingService",
            "Load",
            lua.create_function(move |lua, (this, table): (AnyUserData, AnyUserData)| {
                receiver(&this, "FeatureMatchingService", "Load")?;
                let referent = table.borrow::<InstanceData>()?.instance.referent();
                let data = host
                    .borrow()
                    .engine
                    .feature_tables
                    .get(&referent)
                    .cloned()
                    .ok_or_else(|| {
                        mlua::Error::RuntimeError(
                            "Load expects a FeatureMatchingTable created by this host".to_owned(),
                        )
                    })?;
                let instance = new_instance(lua, &host, "FeatureMatchingSession")?;
                let session = FeatureSessionData {
                    schema_name: "Features".to_owned(),
                    dimensions: data.dimensions,
                    rows: data.rows,
                    channels: Vec::new(),
                    tag_columns: Vec::new(),
                };
                host.borrow_mut().engine.feature_sessions.insert(
                    instance.borrow::<InstanceData>()?.instance.referent(),
                    session,
                );
                Ok(Value::UserData(instance))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingService",
            "LoadAsync",
            lua.create_function(
                move |_, (this, content): (AnyUserData, Value)| -> mlua::Result<()> {
                receiver(&this, "FeatureMatchingService", "LoadAsync")?;
                let _ = content_text(&content)?;
                let _ = &host;
                Err(mlua::Error::RuntimeError(
                    "FeatureMatchingService:LoadAsync requires the asset service, which this host does not run"
                        .to_owned(),
                ))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingTable",
            "GetSchema",
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = receiver(&this, "FeatureMatchingTable", "GetSchema")?;
                let schema = host
                    .borrow()
                    .engine
                    .feature_tables
                    .get(&instance.referent())
                    .and_then(|data| data.schema.clone());
                match schema {
                    Some(schema) => Ok(Value::Table(schema)),
                    None => Ok(Value::Table(lua.create_table()?)),
                }
            }),
        )?;
    }
    // Session accessors answer from the table's stored metadata.
    for member in ["GetChannels", "GetTagColumns"] {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingSession",
            member,
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = receiver(&this, "FeatureMatchingSession", member)?;
                let values = host
                    .borrow()
                    .engine
                    .feature_sessions
                    .get(&instance.referent())
                    .map(|session| {
                        if member == "GetChannels" {
                            session.channels.clone()
                        } else {
                            session.tag_columns.clone()
                        }
                    })
                    .unwrap_or_default();
                let table = lua.create_table()?;
                for (index, value) in values.iter().enumerate() {
                    table.raw_set(index + 1, value.as_str())?;
                }
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingSession",
            "GetDimensionCount",
            lua.create_function(move |_, this: AnyUserData| {
                let instance = receiver(&this, "FeatureMatchingSession", "GetDimensionCount")?;
                Ok(host
                    .borrow()
                    .engine
                    .feature_sessions
                    .get(&instance.referent())
                    .map(|session| session.dimensions as i64)
                    .unwrap_or(0))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingSession",
            "GetRowCount",
            lua.create_function(move |_, this: AnyUserData| {
                let instance = receiver(&this, "FeatureMatchingSession", "GetRowCount")?;
                Ok(host
                    .borrow()
                    .engine
                    .feature_sessions
                    .get(&instance.referent())
                    .map(|session| session.rows as i64)
                    .unwrap_or(0))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingSession",
            "GetSchemaName",
            lua.create_function(move |_, this: AnyUserData| {
                let instance = receiver(&this, "FeatureMatchingSession", "GetSchemaName")?;
                Ok(host
                    .borrow()
                    .engine
                    .feature_sessions
                    .get(&instance.referent())
                    .map(|session| session.schema_name.clone())
                    .unwrap_or_default())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingSession",
            "GetFeatureRow",
            lua.create_function(move |lua, (this, row): (AnyUserData, i64)| {
                let instance = receiver(&this, "FeatureMatchingSession", "GetFeatureRow")?;
                let rows = host
                    .borrow()
                    .engine
                    .feature_sessions
                    .get(&instance.referent())
                    .map(|session| session.rows)
                    .unwrap_or(0);
                if row < 1 || row as usize > rows {
                    return Err(mlua::Error::RuntimeError(format!(
                        "GetFeatureRow: row {row} is out of bounds"
                    )));
                }
                lua.create_buffer(Vec::new())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingSession",
            "GetFeatureRows",
            lua.create_function(move |lua, (this, rows): (AnyUserData, Table)| {
                let instance = receiver(&this, "FeatureMatchingSession", "GetFeatureRows")?;
                let count = host
                    .borrow()
                    .engine
                    .feature_sessions
                    .get(&instance.referent())
                    .map(|session| session.rows)
                    .unwrap_or(0);
                let table = lua.create_table()?;
                for (index, row) in rows.sequence_values::<i64>().enumerate() {
                    let row = row?;
                    if row < 1 || row as usize > count {
                        return Err(mlua::Error::RuntimeError(format!(
                            "GetFeatureRows: row {row} is out of bounds"
                        )));
                    }
                    table.raw_set(index + 1, lua.create_buffer(Vec::new())?)?;
                }
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "FeatureMatchingSession",
            "GetMetadataRow",
            lua.create_function(move |lua, (this, row): (AnyUserData, i64)| {
                let instance = receiver(&this, "FeatureMatchingSession", "GetMetadataRow")?;
                let rows = host
                    .borrow()
                    .engine
                    .feature_sessions
                    .get(&instance.referent())
                    .map(|session| session.rows)
                    .unwrap_or(0);
                if row < 1 || row as usize > rows {
                    return Err(mlua::Error::RuntimeError(format!(
                        "GetMetadataRow: row {row} is out of bounds"
                    )));
                }
                lua.create_table()
            }),
        )?;
    }
    for member in ["Search", "SearchBatch", "StandardizeQuery"] {
        insert(
            methods,
            "FeatureMatchingSession",
            member,
            typed_error(
                lua,
                "FeatureMatchingSession",
                member,
                "the feature-matching engine is not run by this host",
            ),
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// InsertService
// ---------------------------------------------------------------------------

/// Registers the `InsertService` members.
fn install_insert_service(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "InsertService",
            "Insert",
            lua.create_function(move |_, (this, value): (AnyUserData, Value)| {
                receiver(&this, "InsertService", "Insert")?;
                let instance = instance_arg(&value, "Insert", "Instance")?;
                let workspace = host.borrow().workspace.clone().ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "InsertService:Insert: the data model has no Workspace".to_owned(),
                    )
                })?;
                instance
                    .set_parent(Some(&workspace))
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))
            }),
        )?;
    }
    for (member, args) in [
        ("ApproveAssetId", "assetId"),
        ("ApproveAssetVersionId", "assetVersionId"),
    ] {
        insert(
            methods,
            "InsertService",
            member,
            lua.create_function(move |_, (_this, _value): (AnyUserData, i64)| {
                // Documented deprecated no-op.
                let _ = args;
                Ok(())
            }),
        )?;
    }
    for member in [
        "GetFreeDecals",
        "GetFreeDecalsAsync",
        "GetFreeModels",
        "GetFreeModelsAsync",
    ] {
        insert(
            methods,
            "InsertService",
            member,
            typed_error(
                lua,
                "InsertService",
                member,
                "the asset catalog is not available offline",
            ),
        )?;
    }
    for member in [
        "GetBaseCategories",
        "GetBaseSets",
        "GetCollection",
        "GetUserCategories",
        "GetUserSets",
    ] {
        insert(
            methods,
            "InsertService",
            member,
            typed_error(
                lua,
                "InsertService",
                member,
                "the asset catalog is not available offline",
            ),
        )?;
    }
    insert(
        methods,
        "InsertService",
        "CreateMeshPartAsync",
        typed_error(
            lua,
            "InsertService",
            "CreateMeshPartAsync",
            "mesh asset decoding is not exposed to the script host",
        ),
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// EncodingService
// ---------------------------------------------------------------------------

/// The lowercase hex text of one digest.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Decodes one Zstd frame with a bounded output size.
fn decompress_zstd(input: &[u8]) -> mlua::Result<Vec<u8>> {
    use std::io::Read as _;
    const LIMIT: u64 = 64 * 1024 * 1024;
    let mut decoder = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(
        std::io::Cursor::new(input),
        LIMIT,
    )
    .map_err(|_| mlua::Error::RuntimeError("DecompressBuffer: malformed Zstd header".to_owned()))?;
    let mut output = Vec::new();
    decoder
        .by_ref()
        .take(LIMIT)
        .read_to_end(&mut output)
        .map_err(|_| {
            mlua::Error::RuntimeError("DecompressBuffer: malformed Zstd frame".to_owned())
        })?;
    Ok(output)
}

/// Registers the `EncodingService` members.
fn install_encoding(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    use base64::Engine as _;
    let _ = host;
    insert(
        methods,
        "EncodingService",
        "Base64Encode",
        lua.create_function(
            |lua, (this, input, _pad): (AnyUserData, mlua::Buffer, Option<bool>)| {
                receiver(&this, "EncodingService", "Base64Encode")?;
                let text = base64::engine::general_purpose::STANDARD.encode(input.to_vec());
                lua.create_buffer(text.into_bytes())
            },
        ),
    )?;
    insert(
        methods,
        "EncodingService",
        "Base64Decode",
        lua.create_function(|lua, (this, input): (AnyUserData, mlua::Buffer)| {
            receiver(&this, "EncodingService", "Base64Decode")?;
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(input.to_vec())
                .map_err(|_| {
                    mlua::Error::RuntimeError("Base64Decode: invalid base64 input".to_owned())
                })?;
            lua.create_buffer(decoded)
        }),
    )?;
    for (member, enum_name) in [
        ("ComputeBufferHash", "HashAlgorithm"),
        ("ComputeStringHash", "HashAlgorithm"),
    ] {
        insert(
            methods,
            "EncodingService",
            member,
            lua.create_function(
                move |lua, (this, input, algorithm): (AnyUserData, Value, Value)| {
                    receiver(&this, "EncodingService", member)?;
                    let (name, _) = enum_item_arg(&algorithm, enum_name, member)?;
                    let bytes: Vec<u8> = match &input {
                        Value::String(text) => text.as_bytes().to_vec(),
                        Value::Buffer(buffer) => buffer.to_vec(),
                        _ => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "invalid argument to '{member}' (string or buffer expected)"
                            )));
                        }
                    };
                    let digest = match name.as_str() {
                        "Md5" => hex(&md5::compute(&bytes).0).into_bytes(),
                        "Sha256" => {
                            use sha2::Digest as _;
                            hex(&sha2::Sha256::digest(&bytes)).into_bytes()
                        }
                        other => {
                            return Err(mlua::Error::RuntimeError(format!(
                                "{member}: the {other} hash is not available in this host"
                            )));
                        }
                    };
                    if member == "ComputeStringHash" {
                        Ok(Value::String(lua.create_string(&digest)?))
                    } else {
                        Ok(Value::Buffer(lua.create_buffer(digest)?))
                    }
                },
            ),
        )?;
    }
    insert(
        methods,
        "EncodingService",
        "CompressBuffer",
        typed_error(
            lua,
            "EncodingService",
            "CompressBuffer",
            "the host links a Zstd decoder but no encoder",
        ),
    )?;
    insert(
        methods,
        "EncodingService",
        "DecompressBuffer",
        lua.create_function(
            |lua, (this, input, algorithm): (AnyUserData, mlua::Buffer, Value)| {
                receiver(&this, "EncodingService", "DecompressBuffer")?;
                let (name, _) =
                    enum_item_arg(&algorithm, "CompressionAlgorithm", "DecompressBuffer")?;
                if name != "Zstd" {
                    return Err(mlua::Error::RuntimeError(format!(
                        "DecompressBuffer: {name} is not a supported compression algorithm"
                    )));
                }
                let output = decompress_zstd(&input.to_vec())?;
                lua.create_buffer(output)
            },
        ),
    )?;
    insert(
        methods,
        "EncodingService",
        "GetDecompressedBufferSize",
        lua.create_function(
            |_, (this, input, algorithm): (AnyUserData, mlua::Buffer, Value)| {
                receiver(&this, "EncodingService", "GetDecompressedBufferSize")?;
                let (name, _) = enum_item_arg(
                    &algorithm,
                    "CompressionAlgorithm",
                    "GetDecompressedBufferSize",
                )?;
                if name != "Zstd" {
                    return Err(mlua::Error::RuntimeError(format!(
                        "GetDecompressedBufferSize: {name} is not a supported compression algorithm"
                    )));
                }
                Ok(decompress_zstd(&input.to_vec())?.len() as i64)
            },
        ),
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// TestCase
// ---------------------------------------------------------------------------

/// Records one failed `TestCase` check.
fn test_case_failure(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    message: &str,
) -> mlua::Result<()> {
    {
        let mut state = host.borrow_mut();
        state
            .engine
            .test_cases
            .entry(instance.referent())
            .or_default()
            .failures
            .push(message.to_owned());
        let text = format!("TestCase failed: {message}");
        state.output.push(crate::OutputRecord {
            kind: crate::OutputKind::Warn,
            text,
        });
    }
    crate::host::flush(lua, host).map_err(mlua::Error::from)
}

/// Registers the `TestCase` members.
fn install_test_case(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCase",
            "Check",
            lua.create_function(
                move |lua,
                      (this, actual, expected, message): (
                    AnyUserData,
                    Value,
                    Value,
                    Option<String>,
                )| {
                    let instance = receiver(&this, "TestCase", "Check")?;
                    if actual != expected {
                        let message = message.unwrap_or_default();
                        test_case_failure(lua, &host, &instance, &message)?;
                    }
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCase",
            "Require",
            lua.create_function(
                move |lua,
                      (this, actual, expected, message): (
                    AnyUserData,
                    Value,
                    Value,
                    Option<String>,
                )| {
                    let instance = receiver(&this, "TestCase", "Require")?;
                    if actual != expected {
                        let message = message.unwrap_or_default();
                        test_case_failure(lua, &host, &instance, &message)?;
                        return Err(mlua::Error::RuntimeError(format!(
                            "Require failed: {message}"
                        )));
                    }
                    Ok(())
                },
            ),
        )?;
    }
    for member in ["Assert", "AssertLegacy", "RequireLegacy"] {
        let host = Rc::clone(host);
        let throws = member != "AssertLegacy";
        insert(
            methods,
            "TestCase",
            member,
            lua.create_function(
                move |lua,
                      (this, condition, message, _source, _line): (
                    AnyUserData,
                    bool,
                    Option<String>,
                    Option<Value>,
                    Option<i64>,
                )| {
                    let instance = receiver(&this, "TestCase", member)?;
                    if !condition {
                        let message = message.unwrap_or_default();
                        test_case_failure(lua, &host, &instance, &message)?;
                        if throws {
                            return Err(mlua::Error::RuntimeError(format!(
                                "{member} failed: {message}"
                            )));
                        }
                    }
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCase",
            "Message",
            lua.create_function(
                move |_,
                      (this, _text, _source, _line): (
                    AnyUserData,
                    String,
                    Option<Value>,
                    Option<i64>,
                )| {
                    receiver(&this, "TestCase", "Message")?;
                    let _ = &host;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCase",
            "EndTest",
            lua.create_function(
                move |_,
                      (this, _message, _source, _line): (
                    AnyUserData,
                    Option<String>,
                    Option<Value>,
                    Option<i64>,
                )| {
                    let instance = receiver(&this, "TestCase", "EndTest")?;
                    host.borrow_mut()
                        .engine
                        .test_cases
                        .entry(instance.referent())
                        .or_default()
                        .ended = true;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCase",
            "GetTestTags",
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = receiver(&this, "TestCase", "GetTestTags")?;
                let tags = host
                    .borrow()
                    .engine
                    .test_cases
                    .get(&instance.referent())
                    .map(|state| state.tags.clone())
                    .unwrap_or_default();
                let table = lua.create_table()?;
                for (index, tag) in tags.iter().enumerate() {
                    table.raw_set(index + 1, tag.as_str())?;
                }
                Ok(table)
            }),
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Remaining engine services
// ---------------------------------------------------------------------------

/// A value read with a default when the argument is absent.
fn optional_string(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text
            .to_str()
            .map(|text| text.to_string())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// The `SmoothDamp` spring step for one scalar.
fn smooth_damp_scalar(
    current: f32,
    target: f32,
    velocity: f32,
    smooth_time: f32,
    max_speed: f32,
    dt: f32,
) -> (f32, f32) {
    let smooth_time = smooth_time.max(0.0001);
    let omega = 2.0 / smooth_time;
    let x = omega * dt;
    let exp = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x);
    let change = current - target;
    let temp = (velocity + omega * change) * dt;
    let mut velocity = (velocity - omega * temp) * exp;
    let mut output = target + (change + temp) * exp;
    if max_speed.is_finite() && max_speed > 0.0 {
        let maximum = max_speed * smooth_time;
        let offset = output - target;
        if offset.abs() > maximum {
            output = target + maximum * offset.signum();
            velocity *= maximum / offset.abs();
        }
    }
    (output, velocity)
}

/// Registers the remaining engine-service families.
fn install_remaining(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    methods: &mut HashMap<(String, String), Function>,
) -> Result<(), ScriptError> {
    // -- AdService ---------------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "AdService",
            "CreateAdRewardFromDevProductId",
            lua.create_function(move |lua, (this, product): (AnyUserData, i64)| {
                receiver(&this, "AdService", "CreateAdRewardFromDevProductId")?;
                let instance = new_instance(lua, &host, "AdReward")?;
                instance
                    .borrow::<InstanceData>()?
                    .instance
                    .load_property("AssetId", Variant::Int64(product))
                    .ok();
                Ok(Value::UserData(instance))
            }),
        )?;
    }
    for member in [
        "RegisterAdOpportunityAsync",
        "RegisterDisclosureButton",
        "RegisterImpressionSource",
        "UnregisterAdOpportunity",
    ] {
        let host = Rc::clone(host);
        let member: &'static str = match member {
            "RegisterAdOpportunityAsync" => "RegisterAdOpportunityAsync",
            "RegisterDisclosureButton" => "RegisterDisclosureButton",
            "RegisterImpressionSource" => "RegisterImpressionSource",
            _ => "UnregisterAdOpportunity",
        };
        insert(
            methods,
            "AdService",
            member,
            lua.create_function(move |_, (this, value): (AnyUserData, Value)| {
                receiver(&this, "AdService", member)?;
                let _ = instance_arg(&value, member, "Instance")?;
                let _ = &host;
                Ok(())
            }),
        )?;
    }
    for member in ["ShowVideoAd", "ShowRewardedVideoAdAsync"] {
        insert(
            methods,
            "AdService",
            member,
            typed_error(
                lua,
                "AdService",
                member,
                "no ad is loaded; this host does not serve ads",
            ),
        )?;
    }

    // -- CollectionService ------------------------------------------------
    insert(
        methods,
        "CollectionService",
        "CreateCollection",
        typed_error(
            lua,
            "CollectionService",
            "CreateCollection",
            "content collections are not managed by this host",
        ),
    )?;
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CollectionService",
            "GetCollections",
            lua.create_function(move |lua, (this, _instance): (AnyUserData, Value)| {
                receiver(&this, "CollectionService", "GetCollections")?;
                let _ = &host;
                lua.create_table()
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CollectionService",
            "GetCollection",
            lua.create_function(move |lua, (this, _class): (AnyUserData, String)| {
                receiver(&this, "CollectionService", "GetCollection")?;
                let _ = &host;
                lua.create_table()
            }),
        )?;
    }

    // -- CommerceService --------------------------------------------------
    for member in [
        "GetCommerceProductInfoAsync",
        "PromptCommerceProductPurchase",
        "PromptRealWorldCommerceBrowser",
    ] {
        insert(
            methods,
            "CommerceService",
            member,
            typed_error(
                lua,
                "CommerceService",
                member,
                "the commerce backend is not available offline",
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "CommerceService",
            "UserEligibleForRealWorldCommerceAsync",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(
                    &this,
                    "CommerceService",
                    "UserEligibleForRealWorldCommerceAsync",
                )?;
                let _ = &host;
                Ok(false)
            }),
        )?;
    }

    // -- ConfigService ----------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ConfigService",
            "SetTestingValue",
            lua.create_function(
                move |lua, (this, key, value): (AnyUserData, String, Value)| {
                    receiver(&this, "ConfigService", "SetTestingValue")?;
                    let value =
                        lua_to_variant(lua, &host, &value, None).map_err(mlua::Error::from)?;
                    host.borrow_mut().engine.config_testing.insert(key, value);
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ConfigService",
            "ClearTestingValue",
            lua.create_function(move |_, (this, key): (AnyUserData, String)| {
                receiver(&this, "ConfigService", "ClearTestingValue")?;
                host.borrow_mut().engine.config_testing.remove(&key);
                Ok(())
            }),
        )?;
    }
    for member in ["GetConfigAsync", "GetConfigForPlayerAsync"] {
        let host = Rc::clone(host);
        let member: &'static str = if member == "GetConfigAsync" {
            "GetConfigAsync"
        } else {
            "GetConfigForPlayerAsync"
        };
        insert(
            methods,
            "ConfigService",
            member,
            lua.create_function(move |lua, (this, _player): (AnyUserData, Option<Value>)| {
                receiver(&this, "ConfigService", member)?;
                let instance = new_instance(lua, &host, "ConfigSnapshot")?;
                Ok(Value::UserData(instance))
            }),
        )?;
    }

    // -- ContextActionService labels --------------------------------------
    for member in ["SetTitle", "SetDescription", "SetImage"] {
        let host = Rc::clone(host);
        let member: &'static str = match member {
            "SetTitle" => "SetTitle",
            "SetDescription" => "SetDescription",
            _ => "SetImage",
        };
        insert(
            methods,
            "ContextActionService",
            member,
            lua.create_function(
                move |_, (this, action, value): (AnyUserData, String, String)| {
                    receiver(&this, "ContextActionService", member)?;
                    let mut state = host.borrow_mut();
                    let label = state.engine.action_labels.entry(action).or_default();
                    match member {
                        "SetTitle" => label.title = value,
                        "SetDescription" => label.description = value,
                        _ => label.image = value,
                    }
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ContextActionService",
            "SetPosition",
            lua.create_function(
                move |_, (this, action, position): (AnyUserData, String, Value)| {
                    receiver(&this, "ContextActionService", "SetPosition")?;
                    let Value::UserData(userdata) = position else {
                        return Err(mlua::Error::RuntimeError(
                            "SetPosition expects a UDim2".to_owned(),
                        ));
                    };
                    let position = userdata
                        .borrow::<crate::datatypes::LuaType<UDim2>>()
                        .map(|value| value.0)
                        .map_err(|_| {
                            mlua::Error::RuntimeError("SetPosition expects a UDim2".to_owned())
                        })?;
                    host.borrow_mut()
                        .engine
                        .action_labels
                        .entry(action)
                        .or_default()
                        .position = Some(position);
                    Ok(())
                },
            ),
        )?;
    }
    for member in ["BindActivate", "UnbindActivate"] {
        insert(
            methods,
            "ContextActionService",
            member,
            lua.create_function(move |_, _args: MultiValue| {
                // Touch-button activation bindings are recorded only while a
                // custom touch button exists; this host renders none.
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ContextActionService",
            "GetButton",
            lua.create_function(move |_, (this, _action): (AnyUserData, String)| {
                receiver(&this, "ContextActionService", "GetButton")?;
                let _ = &host;
                Ok(Value::Nil)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ContextActionService",
            "GetCurrentLocalToolIcon",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "ContextActionService", "GetCurrentLocalToolIcon")?;
                let _ = &host;
                Ok(Value::String(lua.create_string("")?))
            }),
        )?;
    }

    // -- ExperienceNotificationService ------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ExperienceNotificationService",
            "CanPromptOptInAsync",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(
                    &this,
                    "ExperienceNotificationService",
                    "CanPromptOptInAsync",
                )?;
                let _ = &host;
                Ok(false)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ExperienceNotificationService",
            "PromptOptIn",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "ExperienceNotificationService", "PromptOptIn")?;
                let _ = &host;
                Ok(())
            }),
        )?;
    }

    // -- ExplorerServiceVisibilityService ---------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ExplorerServiceVisibilityService",
            "GetServiceVisibility",
            lua.create_function(move |_, (this, service): (AnyUserData, Value)| {
                receiver(
                    &this,
                    "ExplorerServiceVisibilityService",
                    "GetServiceVisibility",
                )?;
                instance_arg(&service, "GetServiceVisibility", "Instance")?;
                let _ = &host;
                Ok(true)
            }),
        )?;
    }

    // -- GamePassService --------------------------------------------------
    insert(
        methods,
        "GamePassService",
        "PlayerHasPass",
        typed_error(
            lua,
            "GamePassService",
            "PlayerHasPass",
            "game-pass ownership needs the Roblox API, which this host does not contact",
        ),
    )?;

    // -- GamepadService ---------------------------------------------------
    for (member, has_arg) in [
        ("DisableGamepadCursor", false),
        ("EnableGamepadCursor", true),
    ] {
        let host = Rc::clone(host);
        insert(
            methods,
            "GamepadService",
            member,
            lua.create_function(move |_, (this, gui): (AnyUserData, Option<Value>)| {
                receiver(&this, "GamepadService", member)?;
                if has_arg && let Some(gui) = gui {
                    instance_arg(&gui, member, "GuiObject")?;
                }
                let _ = &host;
                Ok(())
            }),
        )?;
    }

    // -- GeometryService --------------------------------------------------
    for member in [
        "FragmentAsync",
        "GenerateFragmentSites",
        "IntersectAsync",
        "NegateAsync",
        "SeparateAsync",
        "SplitApartAsync",
        "SubtractAsync",
        "SweepPartAsync",
        "UnionAsync",
        "BakeToMeshAsync",
        "CreateBasicMeshPart",
    ] {
        insert(
            methods,
            "GeometryService",
            member,
            typed_error(
                lua,
                "GeometryService",
                member,
                "solid modeling is not run by this host",
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "GeometryService",
            "CalculateConstraintsToPreserve",
            lua.create_function(
                move |lua,
                      (this, source, destination, _options): (
                    AnyUserData,
                    Value,
                    Table,
                    Option<Table>,
                )| {
                    receiver(&this, "GeometryService", "CalculateConstraintsToPreserve")?;
                    instance_arg(&source, "CalculateConstraintsToPreserve", "Instance")?;
                    let _ = destination;
                    let _ = &host;
                    lua.create_table()
                },
            ),
        )?;
    }

    // -- GroupService -----------------------------------------------------
    for member in [
        "GetAlliesAsync",
        "GetEnemiesAsync",
        "GetGroupInfoAsync",
        "GetGroupsAsync",
        "GetRolesInGroupAsync",
        "PromptJoinAsync",
    ] {
        insert(
            methods,
            "GroupService",
            member,
            typed_error(
                lua,
                "GroupService",
                member,
                "the Roblox groups API is not contacted by this host",
            ),
        )?;
    }

    // -- GuiService -------------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "GuiService",
            "SendNotification",
            lua.create_function(move |lua, (this, info): (AnyUserData, Table)| {
                receiver(&this, "GuiService", "SendNotification")?;
                let _ = info;
                let _ = &host;
                Ok(Value::String(lua.create_string("0")?))
            }),
        )?;
    }

    // -- HapticService ----------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "HapticService",
            "IsVibrationSupported",
            lua.create_function(move |_, (this, _input): (AnyUserData, Value)| {
                receiver(&this, "HapticService", "IsVibrationSupported")?;
                let _ = &host;
                Ok(false)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "HapticService",
            "IsMotorSupported",
            lua.create_function(
                move |_, (this, _input, _motor): (AnyUserData, Value, Value)| {
                    receiver(&this, "HapticService", "IsMotorSupported")?;
                    let _ = &host;
                    Ok(false)
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "HapticService",
            "GetMotor",
            lua.create_function(
                move |_, (this, _input, _motor): (AnyUserData, Value, Value)| {
                    receiver(&this, "HapticService", "GetMotor")?;
                    let _ = &host;
                    Ok((Value::Nil, Value::Nil))
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "HapticService",
            "SetMotor",
            lua.create_function(
                move |_,
                      (this, _input, _motor, _values): (
                    AnyUserData,
                    Value,
                    Value,
                    Option<Value>,
                )| {
                    receiver(&this, "HapticService", "SetMotor")?;
                    let _ = &host;
                    Ok(())
                },
            ),
        )?;
    }

    // -- HttpService and HttpRbxApiService --------------------------------
    insert(
        methods,
        "HttpRbxApiService",
        "RequestLimitedAsync",
        typed_error(
            lua,
            "HttpRbxApiService",
            "RequestLimitedAsync",
            "the internal Roblox API is not available to this host",
        ),
    )?;
    for member in [
        ("HttpService", "CreateWebStreamClient"),
        ("HttpService", "GetSecret"),
        ("HttpService", "RequestAccessTokenScopesAsync"),
    ] {
        insert(
            methods,
            member.0,
            member.1,
            typed_error(
                lua,
                member.0,
                member.1,
                "the secure web transport is not installed in this host",
            ),
        )?;
    }

    // -- InstanceRegistryService ------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "InstanceRegistryService",
            "GetIdentity",
            lua.create_function(
                move |_, (this, _scope, _instance): (AnyUserData, Value, Value)| {
                    receiver(&this, "InstanceRegistryService", "GetIdentity")?;
                    let _ = &host;
                    Ok(Value::Nil)
                },
            ),
        )?;
    }

    // -- IntegrityService -------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "IntegrityService",
            "EvaluatePlayerDeviceTrust",
            lua.create_function(move |_, _args: MultiValue| -> mlua::Result<()> {
                let _ = &host;
                Err(mlua::Error::RuntimeError(
                    "IntegrityService.EvaluatePlayerDeviceTrust is an assignable callback and has no default implementation"
                        .to_owned(),
                ))
            }),
        )?;
    }

    // -- JointsService ----------------------------------------------------
    for member in [
        "ClearJoinAfterMoveJoints",
        "CreateJoinAfterMoveJoints",
        "ShowPermissibleJoints",
    ] {
        let host = Rc::clone(host);
        let member: &'static str = match member {
            "ClearJoinAfterMoveJoints" => "ClearJoinAfterMoveJoints",
            "CreateJoinAfterMoveJoints" => "CreateJoinAfterMoveJoints",
            _ => "ShowPermissibleJoints",
        };
        insert(
            methods,
            "JointsService",
            member,
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "JointsService", member)?;
                if member == "ClearJoinAfterMoveJoints" {
                    host.borrow_mut().engine.join_after_move = None;
                }
                Ok(())
            }),
        )?;
    }
    for member in ["SetJoinAfterMoveInstance", "SetJoinAfterMoveTarget"] {
        let host = Rc::clone(host);
        let member: &'static str = if member == "SetJoinAfterMoveInstance" {
            "SetJoinAfterMoveInstance"
        } else {
            "SetJoinAfterMoveTarget"
        };
        insert(
            methods,
            "JointsService",
            member,
            lua.create_function(move |_, (this, value): (AnyUserData, Value)| {
                receiver(&this, "JointsService", member)?;
                let instance = match value {
                    Value::Nil => None,
                    other => Some(instance_arg(&other, member, "Instance")?.referent()),
                };
                host.borrow_mut().engine.join_after_move = instance;
                Ok(())
            }),
        )?;
    }

    // -- LanguageService --------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "LanguageService",
            "GetCapabilitiesUsedInPackageAsync",
            lua.create_function(move |lua, (this, instances): (AnyUserData, Table)| {
                receiver(
                    &this,
                    "LanguageService",
                    "GetCapabilitiesUsedInPackageAsync",
                )?;
                for instance in instances.sequence_values::<Value>() {
                    instance_arg(&instance?, "GetCapabilitiesUsedInPackageAsync", "Instance")?;
                }
                let _ = &host;
                lua.create_table()
            }),
        )?;
    }

    // -- LinkedInstanceService --------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "LinkedInstanceService",
            "IsLinked",
            lua.create_function(move |_, (this, instance): (AnyUserData, Value)| {
                receiver(&this, "LinkedInstanceService", "IsLinked")?;
                instance_arg(&instance, "IsLinked", "Instance")?;
                let _ = &host;
                Ok(false)
            }),
        )?;
    }
    for member in [
        "GetLinkedInstances",
        "GetOverrides",
        "RevertAttributeOverridesAsync",
        "RevertInstanceOverridesAsync",
        "RevertPackageOverridesAsync",
        "RevertPropertyOverridesAsync",
        "Unlink",
    ] {
        let host = Rc::clone(host);
        let member: &'static str = match member {
            "GetLinkedInstances" => "GetLinkedInstances",
            "GetOverrides" => "GetOverrides",
            "RevertAttributeOverridesAsync" => "RevertAttributeOverridesAsync",
            "RevertInstanceOverridesAsync" => "RevertInstanceOverridesAsync",
            "RevertPackageOverridesAsync" => "RevertPackageOverridesAsync",
            "RevertPropertyOverridesAsync" => "RevertPropertyOverridesAsync",
            _ => "Unlink",
        };
        insert(
            methods,
            "LinkedInstanceService",
            member,
            lua.create_function(move |lua, _args: MultiValue| {
                let _ = &host;
                match member {
                    "GetLinkedInstances" => Ok(Value::Table(lua.create_table()?)),
                    "GetOverrides" => {
                        let instance = new_instance(lua, &host, "DataModelDiff")?;
                        Ok(Value::UserData(instance))
                    }
                    _ => Ok(Value::Nil),
                }
            }),
        )?;
    }

    // -- LiveSyncService --------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "LiveSyncService",
            "GetSyncState",
            lua.create_function(move |_, (this, instance): (AnyUserData, Value)| {
                receiver(&this, "LiveSyncService", "GetSyncState")?;
                instance_arg(&instance, "GetSyncState", "Instance")?;
                let _ = &host;
                Ok((false, 0_i64))
            }),
        )?;
    }

    // -- MLService and MLSession ------------------------------------------
    for member in ["CreateSessionAsync", "LoadPostProcessModelAsync"] {
        insert(
            methods,
            "MLService",
            member,
            typed_error(
                lua,
                "MLService",
                member,
                "the machine-learning backend is not installed in this host",
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MLService",
            "IsPostProcessReady",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "MLService", "IsPostProcessReady")?;
                let _ = &host;
                Ok(false)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MLService",
            "SetPostProcessEnabled",
            lua.create_function(move |_, (this, _enabled): (AnyUserData, bool)| {
                receiver(&this, "MLService", "SetPostProcessEnabled")?;
                let _ = &host;
                Ok(())
            }),
        )?;
    }
    insert(
        methods,
        "MLSession",
        "ForwardAsync",
        typed_error(
            lua,
            "MLSession",
            "ForwardAsync",
            "the machine-learning backend is not installed in this host",
        ),
    )?;

    // -- MatchmakingService ----------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MatchmakingService",
            "GetServerAttribute",
            lua.create_function(move |lua, (this, name): (AnyUserData, String)| {
                receiver(&this, "MatchmakingService", "GetServerAttribute")?;
                let value = host.borrow().engine.server_attributes.get(&name).cloned();
                match value {
                    Some(value) => Ok((
                        variant_to_lua(lua, &host, &value).map_err(mlua::Error::from)?,
                        Value::Nil,
                    )),
                    None => Ok((
                        Value::Nil,
                        Value::String(
                            lua.create_string(format!("Server attribute '{name}' was not found"))?,
                        ),
                    )),
                }
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MatchmakingService",
            "SetServerAttribute",
            lua.create_function(
                move |lua, (this, name, value): (AnyUserData, String, Value)| {
                    receiver(&this, "MatchmakingService", "SetServerAttribute")?;
                    if name.is_empty() || name.len() > 50 {
                        return Ok((
                            Value::Boolean(false),
                            Value::String(lua.create_string(
                                "Server attribute names must be between 1 and 50 characters",
                            )?),
                        ));
                    }
                    let value =
                        lua_to_variant(lua, &host, &value, None).map_err(mlua::Error::from)?;
                    host.borrow_mut()
                        .engine
                        .server_attributes
                        .insert(name, value);
                    Ok((Value::Boolean(true), Value::Nil))
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MatchmakingService",
            "InitializeServerAttributesForStudio",
            lua.create_function(move |lua, (this, attributes): (AnyUserData, Table)| {
                receiver(
                    &this,
                    "MatchmakingService",
                    "InitializeServerAttributesForStudio",
                )?;
                let mut converted = Vec::new();
                for pair in attributes.pairs::<String, Value>() {
                    let (name, value) = pair?;
                    let value =
                        lua_to_variant(lua, &host, &value, None).map_err(mlua::Error::from)?;
                    converted.push((name, value));
                }
                host.borrow_mut().engine.server_attributes.extend(converted);
                Ok(Value::Boolean(true))
            }),
        )?;
    }

    // -- MaterialService --------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MaterialService",
            "GetBaseMaterialOverride",
            lua.create_function(move |_, (this, material): (AnyUserData, Value)| {
                receiver(&this, "MaterialService", "GetBaseMaterialOverride")?;
                let (_, value) = enum_item_arg(&material, "Material", "GetBaseMaterialOverride")?;
                Ok(host
                    .borrow()
                    .engine
                    .material_overrides
                    .get(&value)
                    .cloned()
                    .unwrap_or_default())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MaterialService",
            "SetBaseMaterialOverride",
            lua.create_function(
                move |_, (this, material, name): (AnyUserData, Value, String)| {
                    receiver(&this, "MaterialService", "SetBaseMaterialOverride")?;
                    let (_, value) =
                        enum_item_arg(&material, "Material", "SetBaseMaterialOverride")?;
                    host.borrow_mut()
                        .engine
                        .material_overrides
                        .insert(value, name);
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MaterialService",
            "GetMaterialVariant",
            lua.create_function(
                move |_, (this, _material, _name): (AnyUserData, Value, String)| {
                    receiver(&this, "MaterialService", "GetMaterialVariant")?;
                    let _ = &host;
                    Ok(Value::Nil)
                },
            ),
        )?;
    }

    // -- MemoryStoreService ----------------------------------------------
    insert(
        methods,
        "MemoryStoreService",
        "GetDistributedCounter",
        typed_error(
            lua,
            "MemoryStoreService",
            "GetDistributedCounter",
            "the local MemoryStore backend has no distributed counters",
        ),
    )?;

    // -- MicroProfilerService --------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MicroProfilerService",
            "GetDataSize",
            lua.create_function(move |_, (this, _slot): (AnyUserData, i64)| {
                receiver(&this, "MicroProfilerService", "GetDataSize")?;
                let _ = &host;
                Ok(0_i64)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MicroProfilerService",
            "GetDataInRange",
            lua.create_function(move |_, _args: MultiValue| {
                let _ = &host;
                Ok(0_i64)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "MicroProfilerService",
            "ProcessCommand",
            lua.create_function(move |_, _args: MultiValue| {
                let _ = &host;
                Ok(0_i64)
            }),
        )?;
    }

    // -- ModerationService -----------------------------------------------
    for (_member, reviewable) in [
        ("BindViolationProcessor", false),
        ("BindReviewableContentEventProcessor", true),
    ] {
        let host = Rc::clone(host);
        let member: &'static str = if reviewable {
            "BindReviewableContentEventProcessor"
        } else {
            "BindViolationProcessor"
        };
        insert(
            methods,
            "ModerationService",
            member,
            lua.create_function(
                move |lua, (this, priority, callback): (AnyUserData, i64, Function)| {
                    receiver(&this, "ModerationService", member)?;
                    let id = {
                        let mut state = host.borrow_mut();
                        let id = state.engine.next_moderation_id;
                        state.engine.next_moderation_id += 1;
                        if reviewable {
                            state
                                .engine
                                .reviewable_processors
                                .push((id, priority, callback));
                        } else {
                            state
                                .engine
                                .violation_processors
                                .push((id, priority, callback));
                        }
                        id
                    };
                    let connection = lua.create_table()?;
                    connection.set("Connected", true)?;
                    let disconnect_host = Rc::clone(&host);
                    let disconnect = lua.create_function(move |_, _: Value| {
                        let mut state = disconnect_host.borrow_mut();
                        state
                            .engine
                            .violation_processors
                            .retain(|(existing, _, _)| *existing != id);
                        state
                            .engine
                            .reviewable_processors
                            .retain(|(existing, _, _)| *existing != id);
                        Ok(())
                    })?;
                    connection.set("Disconnect", disconnect)?;
                    Ok(connection)
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ModerationService",
            "CreateReviewableContentKey",
            lua.create_function(move |_, (this, content): (AnyUserData, Value)| {
                receiver(&this, "ModerationService", "CreateReviewableContentKey")?;
                let content = content_text(&content)?;
                let _ = &host;
                Ok(format!("{:016x}", fnv1a(content.as_bytes())))
            }),
        )?;
    }
    insert(
        methods,
        "ModerationService",
        "CreateReviewableContentAsync",
        typed_error(
            lua,
            "ModerationService",
            "CreateReviewableContentAsync",
            "the moderation backend is not available offline",
        ),
    )?;
    insert(
        methods,
        "ModerationService",
        "InternalRequestReviewableContentReviewAsync",
        typed_error(
            lua,
            "ModerationService",
            "InternalRequestReviewableContentReviewAsync",
            "the moderation backend is not available offline",
        ),
    )?;
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "ModerationService",
            "MockViolationCallbackAsync",
            lua.create_function(move |_, (this, report): (AnyUserData, Table)| {
                receiver(&this, "ModerationService", "MockViolationCallbackAsync")?;
                let processors: Vec<(i64, Function)> = host
                    .borrow()
                    .engine
                    .violation_processors
                    .iter()
                    .map(|(_, priority, callback)| (*priority, callback.clone()))
                    .collect();
                for (_, callback) in processors {
                    callback.call::<()>(Value::Table(report.clone()))?;
                }
                Ok(())
            }),
        )?;
    }

    // -- OpenCloudService -------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "OpenCloudService",
            "GetApiV1",
            lua.create_function(move |lua, this: AnyUserData| {
                receiver(&this, "OpenCloudService", "GetApiV1")?;
                new_instance(lua, &host, "OpenCloudApiV1").map(Value::UserData)
            }),
        )?;
    }
    insert(
        methods,
        "OpenCloudService",
        "InvokeAsync",
        typed_error(
            lua,
            "OpenCloudService",
            "InvokeAsync",
            "the Open Cloud transport is not installed in this host",
        ),
    )?;

    // -- PlayerViewService ------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "PlayerViewService",
            "GetDeviceCameraCFrame",
            lua.create_function(move |lua, (this, _player): (AnyUserData, Value)| {
                receiver(&this, "PlayerViewService", "GetDeviceCameraCFrame")?;
                let _ = &host;
                variant_to_lua(lua, &host, &Variant::CFrame(rbx_math::CFrame::IDENTITY))
                    .map_err(mlua::Error::from)
            }),
        )?;
    }

    // -- PointsService ----------------------------------------------------
    for member in [
        "GetAwardablePoints",
        "GetPointBalance",
        "GetGamePointBalance",
    ] {
        let host = Rc::clone(host);
        let member: &'static str = match member {
            "GetAwardablePoints" => "GetAwardablePoints",
            "GetPointBalance" => "GetPointBalance",
            _ => "GetGamePointBalance",
        };
        insert(
            methods,
            "PointsService",
            member,
            lua.create_function(move |_, (this, _user_id): (AnyUserData, Option<i64>)| {
                receiver(&this, "PointsService", member)?;
                let _ = &host;
                Ok(0_i64)
            }),
        )?;
    }
    insert(
        methods,
        "PointsService",
        "AwardPoints",
        typed_error(
            lua,
            "PointsService",
            "AwardPoints",
            "the legacy points service has been removed",
        ),
    )?;

    // -- QueueService -----------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "QueueService",
            "GetStandardQueue",
            lua.create_function(move |lua, (this, _name): (AnyUserData, String)| {
                receiver(&this, "QueueService", "GetStandardQueue")?;
                new_instance(lua, &host, "StandardQueue").map(Value::UserData)
            }),
        )?;
    }

    // -- RecommendationService -------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "RecommendationService",
            "RegisterItemAsync",
            lua.create_function(
                move |lua, (this, _player, request): (AnyUserData, Value, Table)| {
                    receiver(&this, "RecommendationService", "RegisterItemAsync")?;
                    let reference = request
                        .get::<Option<String>>("ReferenceId")?
                        .unwrap_or_default();
                    let item_id = format!("item-{:016x}", fnv1a(reference.as_bytes()));
                    host.borrow_mut()
                        .engine
                        .recommendation_items
                        .insert(item_id.clone(), request);
                    let result = lua.create_table()?;
                    result.set("ItemId", item_id)?;
                    result.set("ReferenceId", reference)?;
                    Ok(Value::Table(result))
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "RecommendationService",
            "GetRecommendationItemAsync",
            lua.create_function(move |_, (this, item_id): (AnyUserData, String)| {
                receiver(&this, "RecommendationService", "GetRecommendationItemAsync")?;
                let item = host
                    .borrow()
                    .engine
                    .recommendation_items
                    .get(&item_id)
                    .cloned();
                item.ok_or_else(|| {
                    mlua::Error::RuntimeError(format!(
                        "GetRecommendationItemAsync: no item with id {item_id}"
                    ))
                })
            }),
        )?;
    }
    insert(
        methods,
        "RecommendationService",
        "GenerateItemListAsync",
        typed_error(
            lua,
            "RecommendationService",
            "GenerateItemListAsync",
            "the recommendation backend is not available offline",
        ),
    )?;
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "RecommendationService",
            "RemoveItemAsync",
            lua.create_function(move |_, (this, item_id): (AnyUserData, String)| {
                receiver(&this, "RecommendationService", "RemoveItemAsync")?;
                host.borrow_mut()
                    .engine
                    .recommendation_items
                    .remove(&item_id);
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "RecommendationService",
            "UpdateItemAsync",
            lua.create_function(move |_, (this, request): (AnyUserData, Table)| {
                receiver(&this, "RecommendationService", "UpdateItemAsync")?;
                let Some(item_id) = request.get::<Option<String>>("ItemId")? else {
                    return Err(mlua::Error::RuntimeError(
                        "UpdateItemAsync: the request has no ItemId".to_owned(),
                    ));
                };
                let mut state = host.borrow_mut();
                let Some(existing) = state.engine.recommendation_items.get(&item_id).cloned()
                else {
                    return Ok(());
                };
                for pair in request.pairs::<String, Value>() {
                    let (key, value) = pair?;
                    existing.set(key, value)?;
                }
                state.engine.recommendation_items.insert(item_id, existing);
                Ok(())
            }),
        )?;
    }
    for member in ["LogActionEvent", "LogImpressionEvent", "LogPreferenceEvent"] {
        let host = Rc::clone(host);
        let member: &'static str = match member {
            "LogActionEvent" => "LogActionEvent",
            "LogImpressionEvent" => "LogImpressionEvent",
            _ => "LogPreferenceEvent",
        };
        insert(
            methods,
            "RecommendationService",
            member,
            lua.create_function(move |_, _args: MultiValue| {
                let _ = &host;
                Ok(())
            }),
        )?;
    }

    // -- ReflectionService ------------------------------------------------
    for member in [
        "GetClass",
        "GetClasses",
        "GetEventsOfClass",
        "GetMethodsOfClass",
        "GetPropertiesOfClass",
    ] {
        insert(
            methods,
            "ReflectionService",
            member,
            typed_error(
                lua,
                "ReflectionService",
                member,
                "class and member enumeration is not exposed to the script host",
            ),
        )?;
    }

    // -- RemoteCommandService and RomarkService ---------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "RemoteCommandService",
            "GetExecutingPlayer",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "RemoteCommandService", "GetExecutingPlayer")?;
                let _ = &host;
                Ok(Value::Nil)
            }),
        )?;
    }
    for member in ["GetReceivedUpdateSignal", "GetStoppingSignal"] {
        let host = Rc::clone(host);
        let member: &'static str = if member == "GetReceivedUpdateSignal" {
            "GetReceivedUpdateSignal"
        } else {
            "GetStoppingSignal"
        };
        insert(
            methods,
            "RemoteCommandService",
            member,
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = receiver(&this, "RemoteCommandService", member)?;
                let signal = signal_api::HostSignal::Named {
                    instance: instance.referent(),
                    name: member.to_owned(),
                };
                signal_api::signal_value(lua, &host, signal)
                    .map(Value::UserData)
                    .map_err(mlua::Error::from)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "RemoteCommandService",
            "SendUpdate",
            lua.create_function(move |_, _args: MultiValue| {
                let _ = &host;
                Ok(())
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "RomarkService",
            "EndRemoteRomarkTest",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "RomarkService", "EndRemoteRomarkTest")?;
                let _ = &host;
                Ok(())
            }),
        )?;
    }

    // -- RunService prediction surface -----------------------------------
    for member in [
        "BindToAnimation",
        "BindToAnimationParallel",
        "BindToSimulation",
        "BindToSimulationParallel",
    ] {
        insert(
            methods,
            "RunService",
            member,
            typed_error(
                lua,
                "RunService",
                member,
                "the local frame loop schedules render-step bindings only",
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "RunService",
            "GetPredictionStatus",
            lua.create_function(move |lua, (this, context): (AnyUserData, Value)| {
                receiver(&this, "RunService", "GetPredictionStatus")?;
                instance_arg(&context, "GetPredictionStatus", "Instance")?;
                let _ = &host;
                enum_value(lua, &host, "PredictionStatus", "None")
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "RunService",
            "IsResimulating",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "RunService", "IsResimulating")?;
                let _ = &host;
                Ok(false)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "RunService",
            "SetPredictionMode",
            lua.create_function(
                move |_, (this, context, mode): (AnyUserData, Value, Value)| {
                    receiver(&this, "RunService", "SetPredictionMode")?;
                    instance_arg(&context, "SetPredictionMode", "Instance")?;
                    enum_item_arg(&mode, "PredictionMode", "SetPredictionMode")?;
                    let _ = &host;
                    Ok(())
                },
            ),
        )?;
    }

    // -- SceneAnalysisService --------------------------------------------
    for member in [
        "GetAnimationMemoryAsync",
        "GetAudioMemoryAsync",
        "GetCollisionGeometryMemoryAsync",
        "GetInstanceCompositionAsync",
        "GetScriptMemoryAsync",
        "GetTriangleCompositionAsync",
        "GetUnparentedInstancesAsync",
    ] {
        let member: &'static str = match member {
            "GetAnimationMemoryAsync" => "GetAnimationMemoryAsync",
            "GetAudioMemoryAsync" => "GetAudioMemoryAsync",
            "GetCollisionGeometryMemoryAsync" => "GetCollisionGeometryMemoryAsync",
            "GetInstanceCompositionAsync" => "GetInstanceCompositionAsync",
            "GetScriptMemoryAsync" => "GetScriptMemoryAsync",
            "GetTriangleCompositionAsync" => "GetTriangleCompositionAsync",
            _ => "GetUnparentedInstancesAsync",
        };
        insert(
            methods,
            "SceneAnalysisService",
            member,
            typed_error(
                lua,
                "SceneAnalysisService",
                member,
                "scene-analysis profiling data is not collected by this host",
            ),
        )?;
    }

    // -- SerializationService --------------------------------------------
    for member in [
        "DeserializeInstancesAsync",
        "SerializeInstancesAsync",
        "SerializeValue",
        "DeserializeValue",
    ] {
        insert(
            methods,
            "SerializationService",
            member,
            typed_error(
                lua,
                "SerializationService",
                member,
                "the serialization format pipeline is not exposed to the script host",
            ),
        )?;
    }

    // -- SoundService -----------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "SoundService",
            "GetInputDevice",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "SoundService", "GetInputDevice")?;
                let device = host
                    .borrow()
                    .engine
                    .sound_input_device
                    .clone()
                    .unwrap_or_default();
                Ok((device, String::new()))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "SoundService",
            "SetInputDevice",
            lua.create_function(
                move |_, (this, name, guid): (AnyUserData, Option<Value>, Option<String>)| {
                    receiver(&this, "SoundService", "SetInputDevice")?;
                    let _ = guid;
                    let name = name.map(|value| optional_string(Some(&value)));
                    host.borrow_mut().engine.sound_input_device = name;
                    Ok(())
                },
            ),
        )?;
    }

    // -- Studio services --------------------------------------------------
    insert(
        methods,
        "StudioDeviceSimulatorService",
        "GetSimulatorStateAsync",
        typed_error(
            lua,
            "StudioDeviceSimulatorService",
            "GetSimulatorStateAsync",
            "Studio device simulators are only available in Studio",
        ),
    )?;
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "StudioDeviceSimulatorService",
            "SetSimulatorControlAsync",
            lua.create_function(move |_, _args: MultiValue| -> mlua::Result<()> {
                let _ = &host;
                Err(mlua::Error::RuntimeError(
                    "StudioDeviceSimulatorService is only available in Studio".to_owned(),
                ))
            }),
        )?;
    }
    for member in ["AddPlayers", "EndTest", "GetTestArgs", "LeaveTest"] {
        insert(
            methods,
            "StudioTestService",
            member,
            typed_error(
                lua,
                "StudioTestService",
                member,
                "Studio test sessions are not run by this host",
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "StudioTestService",
            "CanLeaveTest",
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "StudioTestService", "CanLeaveTest")?;
                let _ = &host;
                Ok(false)
            }),
        )?;
    }

    // -- TestCoordinatorService ------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCoordinatorService",
            "Participant",
            lua.create_function(move |lua, (this, id): (AnyUserData, String)| {
                receiver(&this, "TestCoordinatorService", "Participant")?;
                if let Some(referent) = host
                    .borrow()
                    .engine
                    .coordinator_participants
                    .get(&id)
                    .copied()
                    && let Some(instance) = host.borrow().instance(referent)
                {
                    return instance_api::instance_value(lua, &host, &instance)
                        .map(Value::UserData)
                        .map_err(mlua::Error::from);
                }
                let instance = new_instance(lua, &host, "ParticipantHandle")?;
                instance
                    .borrow::<InstanceData>()?
                    .instance
                    .set_name(&id)
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                host.borrow_mut()
                    .engine
                    .coordinator_participants
                    .insert(id, instance.borrow::<InstanceData>()?.instance.referent());
                Ok(Value::UserData(instance))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCoordinatorService",
            "Signal",
            lua.create_function(
                move |lua, (this, topic, payload): (AnyUserData, String, Table)| {
                    let service = receiver(&this, "TestCoordinatorService", "Signal")?;
                    host.borrow_mut()
                        .engine
                        .coordinator_signals
                        .entry(topic.clone())
                        .or_default()
                        .push(payload.clone());
                    signal_api::fire_named(
                        lua,
                        &host,
                        service.referent(),
                        &format!("Signal:{topic}"),
                        vec![Value::Table(payload)],
                    )
                    .map_err(mlua::Error::from)
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCoordinatorService",
            "AwaitSignalAsync",
            lua.create_function(move |_, (this, topic): (AnyUserData, String)| {
                receiver(&this, "TestCoordinatorService", "AwaitSignalAsync")?;
                let payload = host
                    .borrow()
                    .engine
                    .coordinator_signals
                    .get(&topic)
                    .and_then(|signals| signals.last().cloned());
                payload.ok_or_else(|| {
                    mlua::Error::RuntimeError(format!(
                        "AwaitSignalAsync: no signal has been sent on {topic}"
                    ))
                })
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCoordinatorService",
            "AwaitAllAsync",
            lua.create_function(move |lua, (this, pending): (AnyUserData, Table)| {
                receiver(&this, "TestCoordinatorService", "AwaitAllAsync")?;
                let mut count = 0;
                for id in pending.sequence_values::<String>() {
                    let id = id?;
                    if host
                        .borrow()
                        .engine
                        .coordinator_participants
                        .contains_key(&id)
                    {
                        count += 1;
                    }
                }
                let table = lua.create_table()?;
                for index in 1..=count {
                    table.raw_set(index, lua.create_table()?)?;
                }
                Ok(table)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCoordinatorService",
            "AwaitAnyAsync",
            lua.create_function(move |lua, (this, pending): (AnyUserData, Table)| {
                receiver(&this, "TestCoordinatorService", "AwaitAnyAsync")?;
                for id in pending.sequence_values::<String>() {
                    let id = id?;
                    if host
                        .borrow()
                        .engine
                        .coordinator_participants
                        .contains_key(&id)
                    {
                        return Ok(Value::Table(lua.create_table()?));
                    }
                }
                Ok(Value::Table(lua.create_table()?))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TestCoordinatorService",
            "BarrierAsync",
            lua.create_function(move |_, _args: MultiValue| {
                let _ = &host;
                Ok(())
            }),
        )?;
    }

    // -- TextChatService callback defaults -------------------------------
    for member in ["OnBubbleAdded", "OnChatWindowAdded", "OnIncomingMessage"] {
        let _ = host;
        insert(
            methods,
            "TextChatService",
            member,
            lua.create_function(move |_, _args: MultiValue| Ok(Value::Nil)),
        )?;
    }

    // -- TextService ------------------------------------------------------
    for member in [
        "FilterStringAsync",
        "FilterAndTranslateStringAsync",
        "GetFamilyInfoAsync",
    ] {
        insert(
            methods,
            "TextService",
            member,
            typed_error(
                lua,
                "TextService",
                member,
                "the text-moderation service is not available offline",
            ),
        )?;
    }

    // -- TweenService -----------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "TweenService",
            "SmoothDamp",
            lua.create_function(
                move |lua,
                      (this, current, target, velocity, smooth_time, max_speed, dt): (
                    AnyUserData,
                    Value,
                    Value,
                    Value,
                    f32,
                    Option<f32>,
                    Option<f32>,
                )| {
                    receiver(&this, "TweenService", "SmoothDamp")?;
                    let max_speed = max_speed.unwrap_or(f32::INFINITY);
                    // The host does not store the last frame delta on the
                    // context; a 60 Hz step matches the default client frame.
                    let dt = dt.unwrap_or(1.0 / 60.0);
                    let (value, velocity) = smooth_damp_value(
                        lua,
                        &host,
                        &current,
                        &target,
                        &velocity,
                        smooth_time,
                        max_speed,
                        dt,
                    )?;
                    Ok((value, velocity))
                },
            ),
        )?;
    }

    // -- UniqueIdLookupService -------------------------------------------
    insert(
        methods,
        "UniqueIdLookupService",
        "GetOrCreateUniqueIdRemoteCommand",
        typed_error(
            lua,
            "UniqueIdLookupService",
            "GetOrCreateUniqueIdRemoteCommand",
            "unique-id remote commands are not available to this host",
        ),
    )?;

    // -- UserInputService device surface ---------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "UserInputService",
            "CreateVirtualInput",
            lua.create_function(move |lua, _this: AnyUserData| {
                new_instance(lua, &host, "VirtualInput").map(Value::UserData)
            }),
        )?;
    }
    for member in [
        "GetDeviceAcceleration",
        "GetDeviceGravity",
        "GetDeviceRotation",
    ] {
        let host = Rc::clone(host);
        let member: &'static str = match member {
            "GetDeviceAcceleration" => "GetDeviceAcceleration",
            "GetDeviceGravity" => "GetDeviceGravity",
            _ => "GetDeviceRotation",
        };
        insert(
            methods,
            "UserInputService",
            member,
            lua.create_function(move |lua, _this: AnyUserData| {
                let _ = &host;
                variant_to_lua(lua, &host, &Variant::Vector3(Vector3::new(0.0, 0.0, 0.0)))
                    .map_err(mlua::Error::from)
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "UserInputService",
            "GetUserCFrame",
            lua.create_function(move |lua, (_this, _frame): (AnyUserData, Value)| {
                let _ = &host;
                let cframe =
                    variant_to_lua(lua, &host, &Variant::CFrame(rbx_math::CFrame::IDENTITY))
                        .map_err(mlua::Error::from)?;
                Ok((false, cframe))
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "UserInputService",
            "RecenterUserHeadCFrame",
            lua.create_function(move |_, _this: AnyUserData| {
                let _ = &host;
                Ok(())
            }),
        )?;
    }

    // -- UserService ------------------------------------------------------
    insert(
        methods,
        "UserService",
        "GetUserFromGlobalUserIdAsync",
        typed_error(
            lua,
            "UserService",
            "GetUserFromGlobalUserIdAsync",
            "user lookup needs the Roblox API, which this host does not contact",
        ),
    )?;

    // -- VRService --------------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VRService",
            "GetUserCFrameEnabled",
            lua.create_function(move |_, (_this, _frame): (AnyUserData, Value)| {
                let _ = &host;
                Ok(false)
            }),
        )?;
    }
    {
        let member = "GetTouchpadMode";
        let host = Rc::clone(host);
        insert(
            methods,
            "VRService",
            member,
            lua.create_function(move |lua, (_this, _input): (AnyUserData, Value)| {
                let _ = &host;
                enum_value(lua, &host, "VRTouchpadMode", "Touch")
            }),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VRService",
            "SetTouchpadMode",
            lua.create_function(
                move |_, (_this, _input, mode): (AnyUserData, Value, Value)| {
                    enum_item_arg(&mode, "VRTouchpadMode", "SetTouchpadMode")?;
                    let _ = &host;
                    Ok(())
                },
            ),
        )?;
    }
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VRService",
            "RecenterUserHeadCFrame",
            lua.create_function(move |_, _this: AnyUserData| {
                let _ = &host;
                Ok(())
            }),
        )?;
    }
    insert(
        methods,
        "VRService",
        "RequestNavigation",
        typed_error(
            lua,
            "VRService",
            "RequestNavigation",
            "no VR device is connected",
        ),
    )?;

    // -- VideoCaptureService and VideoService -----------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VideoCaptureService",
            "SetMockInputAsync",
            lua.create_function(move |_, (_this, _input): (AnyUserData, Option<Value>)| {
                let _ = &host;
                Ok(())
            }),
        )?;
    }
    insert(
        methods,
        "VideoService",
        "CreateVideoSamplerAsync",
        typed_error(
            lua,
            "VideoService",
            "CreateVideoSamplerAsync",
            "the video pipeline is not installed in this host",
        ),
    )?;

    // -- VirtualInput -----------------------------------------------------
    for (member, reason) in [
        ("SendKey", "the client input simulator is not installed"),
        (
            "SendMouseButton",
            "the client input simulator is not installed",
        ),
        (
            "SendMouseDelta",
            "the client input simulator is not installed",
        ),
        (
            "SendMousePosition",
            "the client input simulator is not installed",
        ),
        (
            "SendPointerAction",
            "the client input simulator is not installed",
        ),
        (
            "SendTextInput",
            "the client input simulator is not installed",
        ),
        ("SendTouch", "the client input simulator is not installed"),
    ] {
        let host = Rc::clone(host);
        insert(
            methods,
            "VirtualInput",
            member,
            lua.create_function(
                move |_, (_this, _args): (AnyUserData, MultiValue)| -> mlua::Result<()> {
                    let _ = &host;
                    Err(mlua::Error::RuntimeError(format!(
                        "VirtualInput:{member} is not supported by this host: {reason}"
                    )))
                },
            ),
        )?;
    }

    // -- VoiceChatService -------------------------------------------------
    {
        let host = Rc::clone(host);
        insert(
            methods,
            "VoiceChatService",
            "GetChatGroupsAsync",
            lua.create_function(move |lua, _this: AnyUserData| {
                let _ = &host;
                lua.create_table()
            }),
        )?;
    }

    // -- WebSocketService -------------------------------------------------
    insert(
        methods,
        "WebSocketService",
        "CreateClient",
        typed_error(
            lua,
            "WebSocketService",
            "CreateClient",
            "WebSocket connections are not available in this host",
        ),
    )?;

    Ok(())
}

/// A one-shot FNV-1a hash used for local content keys.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Applies one `SmoothDamp` step to a number, vector or `CFrame`.
#[allow(clippy::too_many_arguments)]
fn smooth_damp_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    current: &Value,
    target: &Value,
    velocity: &Value,
    smooth_time: f32,
    max_speed: f32,
    dt: f32,
) -> mlua::Result<(Value, Value)> {
    match (current, target, velocity) {
        (Value::Integer(a), Value::Integer(b), Value::Integer(v)) => {
            let (value, velocity) =
                smooth_damp_scalar(*a as f32, *b as f32, *v as f32, smooth_time, max_speed, dt);
            Ok((Value::Number(value as f64), Value::Number(velocity as f64)))
        }
        (a, b, v) if is_number(a) && is_number(b) && is_number(v) => {
            let (value, velocity) = smooth_damp_scalar(
                as_number(a),
                as_number(b),
                as_number(v),
                smooth_time,
                max_speed,
                dt,
            );
            Ok((Value::Number(value as f64), Value::Number(velocity as f64)))
        }
        (Value::UserData(a), Value::UserData(b), Value::UserData(v)) => {
            if let (Ok(a), Ok(b), Ok(v)) = (
                a.borrow::<crate::datatypes::LuaType<Vector2>>(),
                b.borrow::<crate::datatypes::LuaType<Vector2>>(),
                v.borrow::<crate::datatypes::LuaType<Vector2>>(),
            ) {
                let (x, vx) = smooth_damp_scalar(a.0.x, b.0.x, v.0.x, smooth_time, max_speed, dt);
                let (y, vy) = smooth_damp_scalar(a.0.y, b.0.y, v.0.y, smooth_time, max_speed, dt);
                return Ok((
                    variant_to_lua(lua, host, &Variant::Vector2(Vector2::new(x, y)))
                        .map_err(mlua::Error::from)?,
                    variant_to_lua(lua, host, &Variant::Vector2(Vector2::new(vx, vy)))
                        .map_err(mlua::Error::from)?,
                ));
            }
            if let (Ok(a), Ok(b), Ok(v)) = (
                a.borrow::<crate::datatypes::LuaType<Vector3>>(),
                b.borrow::<crate::datatypes::LuaType<Vector3>>(),
                v.borrow::<crate::datatypes::LuaType<Vector3>>(),
            ) {
                let (x, vx) = smooth_damp_scalar(a.0.x, b.0.x, v.0.x, smooth_time, max_speed, dt);
                let (y, vy) = smooth_damp_scalar(a.0.y, b.0.y, v.0.y, smooth_time, max_speed, dt);
                let (z, vz) = smooth_damp_scalar(a.0.z, b.0.z, v.0.z, smooth_time, max_speed, dt);
                return Ok((
                    variant_to_lua(lua, host, &Variant::Vector3(Vector3::new(x, y, z)))
                        .map_err(mlua::Error::from)?,
                    variant_to_lua(lua, host, &Variant::Vector3(Vector3::new(vx, vy, vz)))
                        .map_err(mlua::Error::from)?,
                ));
            }
            if let (Ok(a), Ok(b), Ok(v)) = (
                a.borrow::<crate::datatypes::LuaType<rbx_math::CFrame>>(),
                b.borrow::<crate::datatypes::LuaType<rbx_math::CFrame>>(),
                v.borrow::<crate::datatypes::LuaType<rbx_math::CFrame>>(),
            ) {
                let (position, linear) =
                    smooth_damp_cframe(a.0, b.0, v.0, smooth_time, max_speed, dt);
                return Ok((
                    variant_to_lua(lua, host, &Variant::CFrame(position))
                        .map_err(mlua::Error::from)?,
                    variant_to_lua(lua, host, &Variant::CFrame(linear))
                        .map_err(mlua::Error::from)?,
                ));
            }
            Err(mlua::Error::RuntimeError(
                "SmoothDamp expects matching number, Vector2, Vector3 or CFrame values".to_owned(),
            ))
        }
        _ => Err(mlua::Error::RuntimeError(
            "SmoothDamp expects matching number, Vector2, Vector3 or CFrame values".to_owned(),
        )),
    }
}

/// Whether a value is a Lua number.
fn is_number(value: &Value) -> bool {
    matches!(value, Value::Integer(_) | Value::Number(_))
}

/// Reads a Lua number as `f32`.
fn as_number(value: &Value) -> f32 {
    match value {
        Value::Integer(value) => *value as f32,
        Value::Number(value) => *value as f32,
        _ => 0.0,
    }
}

/// Applies `SmoothDamp` to a CFrame's position and axis-angle rotation.
fn smooth_damp_cframe(
    current: rbx_math::CFrame,
    target: rbx_math::CFrame,
    velocity: rbx_math::CFrame,
    smooth_time: f32,
    max_speed: f32,
    dt: f32,
) -> (rbx_math::CFrame, rbx_math::CFrame) {
    let (position, linear) = smooth_damp_vector3(
        current.position(),
        target.position(),
        velocity.position(),
        smooth_time,
        max_speed,
        dt,
    );
    let (axis, angle) = current.to_axis_angle();
    let (target_axis, target_angle) = target.to_axis_angle();
    let (velocity_axis, velocity_angle) = velocity.to_axis_angle();
    let _ = velocity_axis;
    let rotation_axis = if axis.magnitude() > 0.0 {
        axis
    } else {
        Vector3::Y_AXIS
    };
    let (rotation, angular) = smooth_damp_scalar(
        axis.dot(rotation_axis) * angle,
        target_axis.dot(rotation_axis) * target_angle,
        velocity_axis.dot(rotation_axis) * velocity_angle,
        smooth_time,
        max_speed,
        dt,
    );
    let frame = rbx_math::CFrame::from_axis_angle(rotation_axis, rotation)
        * rbx_math::CFrame::new(position.x, position.y, position.z);
    let velocity_frame = rbx_math::CFrame::from_axis_angle(rotation_axis, angular)
        * rbx_math::CFrame::new(linear.x, linear.y, linear.z);
    (frame, velocity_frame)
}

/// Applies `SmoothDamp` to a `Vector3` value.
fn smooth_damp_vector3(
    current: Vector3,
    target: Vector3,
    velocity: Vector3,
    smooth_time: f32,
    max_speed: f32,
    dt: f32,
) -> (Vector3, Vector3) {
    let (x, vx) = smooth_damp_scalar(current.x, target.x, velocity.x, smooth_time, max_speed, dt);
    let (y, vy) = smooth_damp_scalar(current.y, target.y, velocity.y, smooth_time, max_speed, dt);
    let (z, vz) = smooth_damp_scalar(current.z, target.z, velocity.z, smooth_time, max_speed, dt);
    (Vector3::new(x, y, z), Vector3::new(vx, vy, vz))
}
