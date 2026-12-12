//! The script context: one Luau VM, its state and its deterministic scheduler.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Table, Thread, Value};
use rbx_dom::{ClassRegistry, Dom, EventObserver, Instance};
use rbx_variant::{EnumValue, Ref, Variant};

use crate::convert::variant_to_lua;
use crate::error::{ErrorRecord, OutputRecord, ScriptError};
use crate::globals;
use crate::metadata::ScriptMetadata;
use crate::signal_api::{self, HostSignal};
use crate::world::WorldQueries;
use crate::{frame, instance_api, require};

/// Which kind of script context a [`ScriptContext`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScriptContextKind {
    /// A server context: `Script` instances with `Legacy` or `Server` run
    /// contexts start here.
    Server,
    /// A client context: `LocalScript` and `RunContext.Client` scripts start
    /// here.
    Client,
    /// A plugin context. Its permission surface is out of scope; only
    /// `RunContext.Plugin` eligibility is modelled.
    Plugin,
}

/// The maximum chained event and deferral generation depth.
pub(crate) const MAX_REENTRANCY: u32 = 10;

/// The light userdata sentinel that marks a scheduler yield request.
const YIELD_MARKER: usize = 0x7275_6e74;

/// The scheduler's yield-request marker as a Luau value.
pub(crate) fn yield_marker() -> Value {
    Value::LightUserData(mlua::LightUserData(YIELD_MARKER as *mut std::ffi::c_void))
}

/// One host thread record.
pub(crate) struct HostThread {
    pub(crate) thread: Thread,
    /// The `LuaSourceContainer` that owns the chunk.
    pub(crate) script: Option<Ref>,
    /// Generation depth assigned to the thread.
    pub(crate) depth: u32,
    /// Whether the thread runs in a desynchronized phase.
    pub(crate) parallel: bool,
    /// Set when the thread has been cancelled; queued work is skipped.
    pub(crate) cancelled: bool,
    /// Set once the thread returns or errors.
    pub(crate) finished: bool,
    /// The module this thread is executing, if any.
    pub(crate) module: Option<Ref>,
    /// Modules currently on this thread's require stack.
    pub(crate) require_stack: Vec<Ref>,
    /// Whether this is a script's main thread.
    pub(crate) main: bool,
    /// Whether this thread runs with core (Roblox script) identity.
    pub(crate) core: bool,
    /// Whether the thread body is the host's error-capturing wrapper.
    pub(crate) wrapped: bool,
    /// Arguments for the first resume of a not-yet-started thread.
    pub(crate) pending_start: Option<Vec<Value>>,
    /// Set when errors raised by this thread must not fire `ScriptContext.Error`.
    pub(crate) suppress_error_signal: bool,
    /// The module that raised the error currently propagating through this
    /// thread, when the error crossed a `require` boundary. It is validated
    /// against the failing module's stored error before being trusted.
    pub(crate) pending_error_origin: Option<Ref>,
    /// The remote invocation this thread answers, when it is a callback.
    pub(crate) remote_response: Option<crate::net::RemoteResponse>,
}

/// Why a timer resumes a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimerKind {
    /// `task.wait`: resumes with the elapsed time.
    TaskWait,
    /// `task.delay`: resumes with the deferred arguments.
    TaskDelay,
    /// Legacy `wait`: resumes with elapsed time and uptime.
    LegacyWait,
    /// Legacy `spawn`: callback receives elapsed time and uptime.
    LegacySpawn,
    /// Legacy `delay`: callback receives no extra arguments.
    LegacyDelay,
    /// `Instance:WaitForChild` or `Instance:WaitForDescendant`: resumes with
    /// `nil` when the deadline passes.
    WaitForChildTimeout,
}

/// One parked `WaitForChild`/`WaitForDescendant` request.
pub(crate) struct ChildWait {
    pub(crate) thread: u64,
    pub(crate) target: Ref,
    pub(crate) name: String,
    pub(crate) recursive: bool,
}

/// The outcome of an `Instance:WaitForChild` request.
pub(crate) enum ChildWaitOutcome {
    /// The child already exists; the call returns it without yielding.
    Found(Instance),
    /// A non-positive timeout returns `nil` without yielding.
    TimedOut,
    /// The calling thread is parked until a matching child appears or the
    /// timeout timer fires.
    Parked,
}

/// A timer waiting for the simulated clock.
pub(crate) struct Timer {
    pub(crate) due: f64,
    pub(crate) seq: u64,
    pub(crate) thread: u64,
    pub(crate) start: f64,
    pub(crate) kind: TimerKind,
    pub(crate) args: Vec<Value>,
}

/// A queued handler invocation or deferred thread start.
pub(crate) enum DeferredJob {
    /// Start an eligible enabled script.
    StartScript { script: Ref, epoch: u64 },
    /// Start an engine-owned core `ModuleScript`.
    StartCoreScript { script: Ref },
    /// Resume a thread through the deferred queue.
    RunThread { thread: u64, args: Vec<Value> },
    /// Invoke one connection handler.
    Call {
        connection: u64,
        handler: Function,
        args: Vec<Value>,
        depth: u32,
        script: Option<Ref>,
        suppress_error_signal: bool,
    },
    /// Resume a `Signal:Wait` waiter.
    ResumeWaiter {
        connection: u64,
        thread: u64,
        args: Vec<Value>,
    },
}

/// A thread queued for a plain resumption.
pub(crate) struct Runnable {
    pub(crate) thread: u64,
    pub(crate) parallel: Option<bool>,
}

/// How a connection invokes its handler.
pub(crate) enum ConnectionHandler {
    /// A normal handler function.
    Function(Function),
    /// A hidden `Signal:Wait` connection owned by this thread.
    Waiter(u64),
}

/// One connection record.
pub(crate) struct ConnectionRecord {
    pub(crate) signal: HostSignal,
    pub(crate) handler: ConnectionHandler,
    pub(crate) once: bool,
    pub(crate) live: bool,
    pub(crate) script: Option<Ref>,
    /// Whether the handler runs with core (Roblox script) identity.
    ///
    /// The owning script is normally enough, but a connection made from a
    /// core `task.spawn` thread has no script of its own; the identity must
    /// still follow the connection, not the engine thread that fires it.
    pub(crate) core: bool,
}

/// Per-script lifecycle state.
#[derive(Debug, Clone)]
pub(crate) struct ScriptRuntime {
    pub(crate) enabled: bool,
    pub(crate) epoch: u64,
    pub(crate) thread: Option<u64>,
}

impl Default for ScriptRuntime {
    fn default() -> Self {
        Self {
            enabled: true,
            epoch: 0,
            thread: None,
        }
    }
}

/// The state of a module in the per-context cache.
pub(crate) enum ModulePhase {
    /// The module thread is running, with waiters in require order.
    Running { thread: u64, waiters: Vec<u64> },
    /// The module returned exactly one value.
    Loaded(Value),
    /// The last run failed; the error and the module that raised it are kept
    /// for the synchronous requester.
    Failed {
        /// The error value that crossed `require`.
        error: Value,
        /// The innermost module whose execution produced the error.
        origin: Ref,
    },
}

/// One live `BasePart:BindToCollisionSummaries()` subscription.
pub(crate) struct CollisionSummarySubscription {
    /// The subscribed part.
    pub(crate) part: Ref,
    /// The callback receiving the per-frame summary array.
    pub(crate) callback: Function,
    /// The script that registered it, for error attribution.
    pub(crate) script: Option<Ref>,
}

/// One render-step binding registered through `RunService`.
pub(crate) struct RenderBinding {
    pub(crate) name: String,
    pub(crate) priority: i64,
    pub(crate) seq: u64,
    pub(crate) callback: Function,
    pub(crate) script: Option<Ref>,
}

/// Prebuilt host functions returned by userdata member lookup.
#[derive(Default)]
pub(crate) struct HostFunctions {
    /// The `EditableMesh` and `EditableImage` members a materialised
    /// instance answers, keyed by member name; the live userdata shares the
    /// same dispatch.
    pub(crate) editable_methods: HashMap<&'static str, Function>,
    pub(crate) instance_methods: HashMap<&'static str, Function>,
    pub(crate) signal_methods: HashMap<&'static str, Function>,
    pub(crate) connection_methods: HashMap<&'static str, Function>,
    pub(crate) enum_methods: HashMap<&'static str, Function>,
    pub(crate) world_methods: HashMap<&'static str, Function>,
    pub(crate) spatial_methods: HashMap<&'static str, Function>,
    /// `BasePart`, `MeshPart`, `PartOperation` and seat members.
    pub(crate) part_methods: HashMap<&'static str, Function>,
    /// `Constraint`, `Attachment`, `Bone` and `IKControl` members.
    pub(crate) constraint_methods: HashMap<&'static str, Function>,
    pub(crate) anim_methods: HashMap<&'static str, Function>,
    pub(crate) net_methods: HashMap<&'static str, Function>,
    /// Text-chat and tool members, keyed by the member name.
    pub(crate) textchat_methods: HashMap<&'static str, Function>,
    pub(crate) tool_methods: HashMap<&'static str, Function>,
    pub(crate) input_methods: HashMap<&'static str, Function>,
    pub(crate) input_action_helper: Option<Function>,
    pub(crate) character_methods: HashMap<&'static str, Function>,
    /// Lua-facing content methods, keyed by class and member name.
    pub(crate) content_methods: HashMap<(String, String), Function>,
    /// Lua-facing server data-service methods, keyed by class and name.
    pub(crate) service_methods: HashMap<(String, String), Function>,
    /// The `content_wait` yielding helper from the prelude.
    pub(crate) content_wait: Option<Function>,
    pub(crate) terrain_methods: HashMap<&'static str, Function>,
    /// The `service_wait` yielding helper from the prelude.
    pub(crate) service_wait: Option<Function>,
    pub(crate) instance_new: Option<Function>,
    pub(crate) instance_from_existing: Option<Function>,
    pub(crate) helper: Option<Function>,
    pub(crate) empty: Option<Function>,
    pub(crate) require_factory: Option<Function>,
    pub(crate) signal_wait_begin: Option<Function>,
    /// The `WaitForChild`/`WaitForDescendant` begin helper from the prelude.
    pub(crate) wait_for_child_begin: Option<Function>,
    pub(crate) enum_root: Option<AnyUserData>,
}

/// One URL pattern registered through `LinkingService:RegisterLuaUrl`.
///
/// A registration is recorded for the host's deep-link dispatcher. The shape
/// is documented in `docs/spec/corescripts-runtime.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaUrlRegistration {
    /// The URL pattern the script registered.
    pub url: String,
    /// The engine-handling policy, when the script supplied one.
    pub policy: Option<String>,
    /// Whether a Lua callback accompanied the registration.
    pub has_callback: bool,
}

/// One live `MessageBusService:Subscribe` callback.
pub(crate) struct MessageSubscription {
    /// The host-assigned subscription id.
    pub(crate) id: u64,
    /// The full message id (`namespace.name`).
    pub(crate) message: String,
    /// The subscriber's callback.
    pub(crate) callback: Function,
    /// Whether the subscription is removed after its first delivery.
    pub(crate) once: bool,
}

/// Everything one script context owns besides the Luau state itself.
pub(crate) struct HostState {
    pub(crate) kind: ScriptContextKind,
    pub(crate) dom: Rc<Dom>,
    /// The Lua state, installed after construction so the emission observer
    /// can dispatch occurrences from inside tree operations.
    pub(crate) lua: Option<Lua>,
    pub(crate) data_model: Instance,
    pub(crate) workspace: Option<Instance>,
    pub(crate) metadata: Rc<dyn ScriptMetadata>,
    pub(crate) time: f64,
    /// The monotonic `os.clock` value. It tracks `time` but advances by a
    /// deterministic step on every read so two events in one frame still get
    /// distinct versions; dependency-tracking code compares those versions.
    pub(crate) clock: f64,
    pub(crate) sim_time: f64,
    pub(crate) booted: bool,
    pub(crate) next_seq: u64,
    pub(crate) next_thread: u64,
    pub(crate) next_connection: u64,
    pub(crate) threads: HashMap<u64, HostThread>,
    pub(crate) thread_keys: HashMap<usize, u64>,
    pub(crate) active: Vec<u64>,
    pub(crate) deferred: VecDeque<DeferredJob>,
    pub(crate) runnable: VecDeque<Runnable>,
    pub(crate) timers: Vec<Timer>,
    pub(crate) legacy_timers: Vec<Timer>,
    pub(crate) connections: HashMap<HostSignal, Vec<u64>>,
    pub(crate) connection_records: HashMap<u64, ConnectionRecord>,
    /// Live `BindToCollisionSummaries` subscriptions, keyed by connection id.
    pub(crate) collision_subscriptions: BTreeMap<u64, CollisionSummarySubscription>,
    /// Threads parked in `WaitForChild`/`WaitForDescendant`.
    pub(crate) child_waits: Vec<ChildWait>,
    pub(crate) output: Vec<OutputRecord>,
    pub(crate) errors: Vec<ErrorRecord>,
    pub(crate) instance_objects: HashMap<Ref, AnyUserData>,
    pub(crate) signal_objects: HashMap<HostSignal, AnyUserData>,
    pub(crate) enum_objects: HashMap<String, AnyUserData>,
    pub(crate) enum_item_objects: HashMap<(String, String), AnyUserData>,
    pub(crate) script_states: HashMap<Ref, ScriptRuntime>,
    pub(crate) modules: HashMap<Ref, ModulePhase>,
    pub(crate) destroyed: HashSet<Ref>,
    pub(crate) functions: HostFunctions,
    pub(crate) reporting_error: bool,
    pub(crate) render_bindings: Vec<RenderBinding>,
    pub(crate) run_service: Option<Ref>,
    pub(crate) script_context: Option<Ref>,
    pub(crate) task_table: Option<Table>,
    pub(crate) signal_wait_method: Option<Function>,
    /// The physics provider installed by the integration layer.
    pub(crate) world: Option<Rc<RefCell<dyn WorldQueries>>>,
    /// The physics step hook installed by the integration layer.
    pub(crate) physics: Option<Rc<RefCell<dyn crate::PhysicsStep>>>,
    /// The tween and animation provider installed by the integration layer.
    pub(crate) anim: Option<Rc<RefCell<dyn crate::AnimProvider>>>,
    /// The cached `AnimationTrack` userdata, keyed by provider handle.
    pub(crate) animation_tracks: HashMap<u64, AnyUserData>,
    /// The Humanoid and player character service installed by the integration
    /// layer.
    pub(crate) character: Option<Rc<RefCell<dyn crate::CharacterService>>>,
    /// The terrain provider installed by the integration layer.
    pub(crate) terrain: Option<Rc<RefCell<dyn crate::TerrainProvider>>>,
    /// Reused output buffer for the physics step.
    pub(crate) physics_output: crate::PhysicsStepOutput,
    /// The network service installed by the integration layer.
    pub(crate) network: Option<Rc<RefCell<dyn crate::NetworkService>>>,
    /// Text-chat engine state owned by this context.
    pub(crate) chat: crate::textchat::ChatRuntime,
    /// `Tool`s currently equipped to a character, for `Equipped` events.
    pub(crate) equipped_tools: HashSet<Ref>,
    /// The audio service installed by the integration layer.
    pub(crate) audio: Option<Rc<RefCell<dyn crate::AudioService>>>,
    /// The effect methods installed by the integration layer.
    pub(crate) effects: Option<Rc<RefCell<dyn crate::EffectService>>>,
    /// The content service installed by the integration layer.
    pub(crate) content: Option<Rc<RefCell<dyn crate::ContentService>>>,
    /// The app shell's engine-only web transport, when a host installed one.
    pub(crate) web_api: Option<Rc<dyn crate::web_api::WebApi>>,
    /// Calls parked until their content phase snapshot is terminal.
    pub(crate) content_waits: Vec<crate::content::ContentWait>,
    /// Per-asset decryption keys registered through `ContentProvider`.
    pub(crate) content_asset_keys: std::collections::BTreeMap<i64, String>,
    /// The fallback decryption key registered through `ContentProvider`.
    pub(crate) content_default_key: Option<String>,
    /// Key storage of the curve instances (`FloatCurve`, `ValueCurve`, ...).
    pub(crate) curves: crate::curve_api::CurveStates,
    /// Animation-graph parameters set through `AnimationTrack:SetParameter`.
    pub(crate) track_parameters: HashMap<u64, HashMap<String, Variant>>,
    /// Animation-graph targets set through `AnimationTrack:SetTargetInstance`.
    pub(crate) track_targets: HashMap<(u64, String), Option<Ref>>,
    /// `(UserInputType, KeyCode)` pairs registered by
    /// `ContextActionService:BindActivate`; pressing one activates the
    /// equipped tool, like mouse button 1.
    pub(crate) activation_bindings: Vec<(u32, u32)>,
    /// Functions registered through the legacy `Chat:RegisterChatCallback`,
    /// keyed by `ChatCallbackType` value.
    pub(crate) chat_callbacks: HashMap<u32, Function>,
    /// Per-instance state of the content classes this host owns (rig
    /// descriptions, feature-search parameters, camera roll, ...).
    pub(crate) content_state: crate::content_state::ContentStates,
    /// The attachment and inverse-kinematics host state.
    pub(crate) constraints: crate::constraint_api::ConstraintState,
    /// Remote-function callbacks assigned on the server.
    pub(crate) on_server_invoke: HashMap<Ref, Function>,
    /// Remote-function callbacks assigned on the client.
    pub(crate) on_client_invoke: HashMap<Ref, Function>,
    /// Remote invocation tokens parked with their calling threads.
    pub(crate) remote_calls: HashMap<u64, u64>,
    /// Network receive or send failures, in occurrence order.
    pub(crate) network_errors: Vec<crate::NetworkError>,
    /// The server data-service runtime installed by the integration layer.
    pub(crate) services: Option<Rc<dyn crate::ServiceRuntime>>,
    /// Host-owned engine-service state (collision ids, capture sessions,
    /// control-state fields, log history and the other local service state).
    pub(crate) engine: crate::engine_service_api::EngineState,
    /// Host-owned server data-service state.
    pub(crate) service_host: crate::services::HostServices,
    /// The persisted user settings shared with the engine.
    pub(crate) settings_store: Rc<RefCell<rbx_services::settings::SettingsStore>>,
    /// The per-place settings behind `PlaceSettings`.
    pub(crate) place_settings_store: Rc<RefCell<rbx_services::place_settings::PlaceSettingsStore>>,
    /// The Lua tables of the settings surface.
    pub(crate) settings_binding: Option<crate::settings::SettingsBinding>,
    /// The input provider installed by the integration layer.
    pub(crate) input: Option<Rc<dyn crate::InputProvider>>,
    /// The `UserInputService` instance that owns script-visible input signals.
    pub(crate) input_service: Option<Ref>,
    /// `Player:GetMouse()` objects, one per player.
    pub(crate) player_mouse: HashMap<Ref, AnyUserData>,
    /// Cached `InputObject` userdata, keyed by view identity. The table has
    /// weak values so an object no script retains can be collected.
    pub(crate) input_objects: Option<Table>,
    /// Binding mutations queued from inside a `ContextActionService` handler.
    pub(crate) input_pending: Vec<crate::input::PendingInputOp>,
    /// Whether a provider batch is currently dispatching.
    pub(crate) input_dispatching: bool,
    /// The GUI interaction provider installed by the integration layer.
    pub(crate) gui: Option<Rc<dyn crate::gui_api::GuiInteraction>>,
    /// The camera projection provider installed by the integration layer.
    pub(crate) camera: Option<Rc<dyn crate::CameraProjection>>,
    /// The font-engine text measurement behind `TextService`.
    pub(crate) text_measure: Option<Rc<dyn crate::TextMeasure>>,
    /// The on-demand text-layout provider behind `TextBounds`.
    pub(crate) text_bounds: Option<Rc<dyn crate::TextBoundsProvider>>,
    /// The resolved style cascade behind `Instance:GetStyled`.
    pub(crate) styled: Option<Rc<dyn crate::style_api::StyledValueProvider>>,
    /// The `GuiService.SelectedObject` referent, when a script selected one.
    pub(crate) selected_object: Option<Ref>,
    /// The client core UI registry, when the host installed one.
    pub(crate) core_gui: Option<Rc<dyn crate::CoreGuiService>>,
    /// Scripts that belong to the protected core UI set.
    pub(crate) core_scripts: HashSet<Ref>,
    /// Scripts (and the modules they require) that run with core identity.
    pub(crate) script_core: HashSet<Ref>,
    /// The engine-held core-script registry, keyed by patch-relative name.
    pub(crate) core_script_sources: HashMap<String, crate::corescript::CoreScriptSource>,
    /// Compiled module sources, keyed by instance.
    pub(crate) module_bytecode: HashMap<Ref, Vec<u8>>,
    /// Core scripts the engine has asked to start at the next boot drain.
    pub(crate) pending_core_starts: Vec<Ref>,
    /// SessionService sessions, keyed by structural identifier name.
    pub(crate) sessions: HashMap<String, HashMap<String, String>>,
    /// The app DataModel's local user id, when the host nominated one.
    pub(crate) local_user_id: Option<i64>,
    /// The SessionService root session id.
    pub(crate) session_root: String,
    /// The SessionService session tag.
    pub(crate) session_tag: String,
    /// Fast flags, engine features and their engine-supplied overrides.
    pub(crate) flags: crate::flags::FastFlags,
    /// URL patterns registered through `LinkingService`, with their callbacks.
    pub(crate) linking_urls: Vec<(LuaUrlRegistration, Option<Function>)>,
    /// Whether the core UI reports keyboard focus.
    pub(crate) gui_focused: bool,
    /// `AppStorageService`/`LocalStorageService` items.
    pub(crate) local_storage: HashMap<String, String>,
    /// `HttpService:RequestInternal` callbacks waiting for the next receive
    /// phase, as the official engine delivers them asynchronously.
    pub(crate) pending_web_callbacks: VecDeque<(bool, Table, Function)>,
    /// Marks a host-delivered callback as running with core-script access.
    pub(crate) callback_core: bool,
    /// Live `MessageBusService:Subscribe` callbacks.
    pub(crate) message_subscriptions: Vec<MessageSubscription>,
    /// The next host-assigned message subscription id.
    pub(crate) next_message_subscription: u64,
    /// The latest payload seen for each message id, for `GetLast`.
    pub(crate) last_messages: HashMap<String, Table>,
    /// Protocol method handlers registered with `SetRequestHandler`.
    pub(crate) protocol_handlers: HashMap<(String, String), Function>,
    /// Messages Lua published, for the host to answer or act on.
    pub(crate) published_messages: VecDeque<(String, Table)>,
    /// A Lua URL waiting for `LinkingService:StartLuaUrlDelivery`.
    pub(crate) pending_lua_url: Option<(String, Option<String>)>,
    /// Whether the app has asked `LinkingService` to start URL delivery.
    pub(crate) lua_url_listening: bool,
    /// The most recently delivered Lua URL.
    pub(crate) last_lua_url: Option<String>,
    /// `MemStorageService` items.
    pub(crate) mem_storage: HashMap<String, String>,
    /// Callbacks bound with `MemStorageService:Bind`/`BindAndFire`.
    pub(crate) mem_storage_bindings: HashMap<String, Vec<(u64, Function)>>,
    /// The next host-assigned MemStorage binding id.
    pub(crate) next_mem_storage_binding: u64,
    /// Localization entries by `LocalizationTable` instance.
    pub(crate) localization_tables:
        HashMap<Ref, std::rc::Rc<Vec<rbx_services::localization::LocalizationEntry>>>,
    /// The core localization tables installed under `LocalizationService`.
    pub(crate) core_localization_tables: Vec<Ref>,
    /// The client's Roblox locale.
    pub(crate) locale: String,
    /// The client system's locale.
    pub(crate) system_locale: String,
    /// `RobloxForcePlayModeRobloxLocaleId`, when a core script set it.
    pub(crate) forced_play_mode_locale: Option<String>,
    /// `StarterGui:RegisterGetCore` callbacks.
    pub(crate) get_core_callbacks: HashMap<String, Function>,
    /// `StarterGui:RegisterSetCore` callbacks.
    pub(crate) set_core_callbacks: HashMap<String, Function>,
    /// The badge awards shared by this context and its peers.
    pub(crate) badge_store: Option<Rc<RefCell<crate::badge_api::BadgeStore>>>,
    /// Instances only core scripts may delete or reparent.
    pub(crate) protected_instances: HashSet<Ref>,
    /// Script-assigned callback members, keyed by instance and member name.
    pub(crate) callback_values: HashMap<(Ref, String), Function>,
    /// Whether each stored callback was registered by a core script.
    pub(crate) callback_core_owners: HashMap<(Ref, String), bool>,
    /// The deprecated `GuiObject:TweenPosition`/`TweenSize` transitions this
    /// host started, keyed by the provider tween handle.
    pub(crate) legacy_tweens: HashMap<u64, crate::gui_api::LegacyTween>,
    /// The legacy tween that owns each `(instance, property)` channel.
    pub(crate) legacy_tween_owners: HashMap<(Ref, String), u64>,
    /// `UIPageLayout:SetCustomSortFunction` comparators, keyed by layout.
    pub(crate) page_sort_functions: HashMap<Ref, Function>,
    /// The generic not-implemented function answered for a reflected method
    /// that has no dedicated implementation, keyed by class and member name.
    pub(crate) unimplemented_methods: HashMap<(String, String), Function>,
    /// Per-instance script metatables installed with `setmetatable` (or
    /// created lazily by `getmetatable`), consulted after ordinary member
    /// lookup.
    pub(crate) instance_metatables: HashMap<Ref, Table>,
    /// Models whose `WorldPivot` has been set explicitly. A model absent from
    /// this set still tracks the centre of its bounding box.
    pub(crate) explicit_world_pivots: HashSet<Ref>,
    /// Per-model persistent-player lists, as stored by
    /// `Model:AddPersistentPlayer`/`RemovePersistentPlayer`.
    pub(crate) persistent_players: HashMap<Ref, Vec<Ref>>,
}

impl HostState {
    /// Sets the local user id and rebuilds its Level-1 session.
    pub(crate) fn set_local_user_identity(&mut self, user_id: Option<i64>) {
        self.local_user_id = user_id;
        // Structural navigation sessions (`level1`, `level2a`, ...) belong to
        // the app's session layer; nominating the local user must not drop
        // them. Only the Level-1 user session metadata is replaced.
        self.session_tag = "L1".to_owned();
        if let Some(user_id) = user_id {
            let mut metadata = std::collections::HashMap::new();
            metadata.insert("userId".to_owned(), user_id.to_string());
            metadata.insert("userid".to_owned(), user_id.to_string());
            metadata.insert("UserId".to_owned(), user_id.to_string());
            metadata.insert("level".to_owned(), "1".to_owned());
            metadata.insert("tagName".to_owned(), "L1".to_owned());
            metadata.insert("SessionType".to_owned(), "L1".to_owned());
            metadata.insert("timestamp".to_owned(), "0".to_owned());
            let root = self.session_root.clone();
            self.sessions.insert(root, metadata.clone());
            self.sessions.insert("L1".to_owned(), metadata);
        }
    }
    fn new(
        kind: ScriptContextKind,
        dom: Dom,
        metadata: Rc<dyn ScriptMetadata>,
    ) -> Result<Self, ScriptError> {
        let data_model = dom.root();
        let workspace = data_model.get_service("Workspace")?;
        let run_service = data_model.get_service("RunService")?;
        let script_context = data_model.get_service("ScriptContext")?;
        // Service creation events are structural only; no script can have
        // connected yet.
        dom.drain_events();
        Ok(Self {
            kind,
            dom: Rc::new(dom),
            lua: None,
            data_model,
            workspace,
            metadata,
            time: 0.0,
            clock: 0.0,
            sim_time: 0.0,
            booted: false,
            next_seq: 0,
            next_thread: 0,
            next_connection: 0,
            threads: HashMap::new(),
            thread_keys: HashMap::new(),
            active: Vec::new(),
            deferred: VecDeque::new(),
            runnable: VecDeque::new(),
            timers: Vec::new(),
            legacy_timers: Vec::new(),
            connections: HashMap::new(),
            connection_records: HashMap::new(),
            collision_subscriptions: BTreeMap::new(),
            child_waits: Vec::new(),
            output: Vec::new(),
            errors: Vec::new(),
            instance_objects: HashMap::new(),
            signal_objects: HashMap::new(),
            enum_objects: HashMap::new(),
            enum_item_objects: HashMap::new(),
            script_states: HashMap::new(),
            modules: HashMap::new(),
            destroyed: HashSet::new(),
            functions: HostFunctions::default(),
            reporting_error: false,
            render_bindings: Vec::new(),
            run_service: run_service.map(|service| service.referent()),
            script_context: script_context.map(|service| service.referent()),
            task_table: None,
            signal_wait_method: None,
            world: None,
            physics: None,
            anim: None,
            animation_tracks: HashMap::new(),
            character: None,
            terrain: None,
            physics_output: crate::PhysicsStepOutput::default(),
            network: None,
            audio: None,
            effects: None,
            content: None,
            web_api: None,
            content_waits: Vec::new(),
            content_asset_keys: std::collections::BTreeMap::new(),
            content_default_key: None,
            curves: HashMap::new(),
            track_parameters: HashMap::new(),
            track_targets: HashMap::new(),
            activation_bindings: Vec::new(),
            chat_callbacks: HashMap::new(),
            content_state: crate::content_state::ContentStates::default(),
            constraints: crate::constraint_api::ConstraintState::default(),
            on_server_invoke: HashMap::new(),
            on_client_invoke: HashMap::new(),
            remote_calls: HashMap::new(),
            network_errors: Vec::new(),
            chat: crate::textchat::ChatRuntime::default(),
            equipped_tools: HashSet::new(),
            services: None,
            engine: crate::engine_service_api::EngineState::default(),
            service_host: crate::services::HostServices::default(),
            settings_store: Rc::new(RefCell::new(rbx_services::settings::SettingsStore::new())),
            place_settings_store: Rc::new(RefCell::new(
                rbx_services::place_settings::PlaceSettingsStore::new(),
            )),
            settings_binding: None,
            input: None,
            input_service: None,
            player_mouse: HashMap::new(),
            input_objects: None,
            input_pending: Vec::new(),
            input_dispatching: false,
            gui: None,
            camera: None,
            text_measure: None,
            text_bounds: None,
            styled: None,
            selected_object: None,
            core_gui: None,
            core_scripts: HashSet::new(),
            script_core: HashSet::new(),
            core_script_sources: HashMap::new(),
            module_bytecode: HashMap::new(),
            pending_core_starts: Vec::new(),
            sessions: HashMap::new(),
            local_user_id: None,
            // SessionService's root session id is a GUID in the native client;
            // the app sends it as the home feed's `sessionId`.
            session_root: crate::services_api::generate_guid(0.0),
            session_tag: "RustbloxSessionTag".to_owned(),
            linking_urls: Vec::new(),
            flags: {
                let mut flags = crate::flags::FastFlags::default();
                flags.set_override(
                    "InGameGlobalGuiInset".to_owned(),
                    crate::flags::FlagValue::String("0".to_owned()),
                );
                // The translation first-run notice is a system message in the
                // chat log, not the floating FTUX bubble above the chat. A
                // local-file source outranks the supplied client settings
                // (which enable the bubble) while a `--fflag` still wins.
                flags.set_supplied(
                    "ChatTranslationShowFTUX".to_owned(),
                    crate::flags::FlagValue::Bool(false),
                    crate::flags::FlagSource::LocalFile,
                );
                // The desktop client ships with avatar chat enabled (the
                // service exists and answers, even though an offline user is
                // not voice-eligible). `GetFFlagAvatarChatServiceEnabled` is
                // `game:GetEngineFeature("AvatarChatServiceEnabled")`, not a
                // fast flag, and `GetFFlagVoiceChatServiceManagerUseAvatarChat`
                // selects the manager that consumes the service handle.
                flags.set_engine_feature("AvatarChatServiceEnabled".to_owned(), true);
                flags.set_override(
                    "VoiceChatServiceManagerUseAvatarChat".to_owned(),
                    crate::flags::FlagValue::Bool(true),
                );
                // The desktop client persists leaderboard visibility in
                // `UserSettings().GameSettings.PlayerListVisible`. The
                // `PlayerListPersistVisibility` flag is
                // `DefineFastFlag(...) and game:GetEngineFeature(
                // "AddPlayerListVisibleSettings")`, so the engine feature is
                // what makes the player list start hidden and Tab toggle it,
                // as the official desktop client does.
                flags.set_engine_feature("AddPlayerListVisibleSettings".to_owned(), true);
                // The production client serves the new leaderboard UI
                // (`PlayerListReskin4`) even though the local desktop bucket
                // carries no value for it; the old compact card is not the V2
                // presentation. The engine default selects the new tree, and
                // `--fflag` still overrides it.
                flags.set_override(
                    "PlayerListReskin4".to_owned(),
                    crate::flags::FlagValue::Bool(true),
                );
                // The reskin tree asserts this precondition. The desktop
                // bucket carries it as true; the engine default keeps the
                // reskin valid in sessions that boot without a settings file.
                flags.set_override(
                    "PlayerListContrastingTeamText".to_owned(),
                    crate::flags::FlagValue::Bool(true),
                );
                // The UniversalApp error reporter reads these engine
                // variables through `settings():GetFVariable` and parses the
                // two limits with `tonumber`. An empty string parses as nil
                // and the app's token-bucket constructor multiplies it, so the
                // host supplies the documented default shape of each value:
                // two numeric limits and three metric names.
                for (name, value) in [
                    ("LuaAppErrorReporterRateLimitThreshold", "10"),
                    ("LuaAppErrorReporterRateLimitIntervalInSec", "60"),
                    ("LuaAppsDiagErrorCounter", "LuaAppErrorCounter"),
                    (
                        "LuaAppsDiagRateLimitedErrorsCounter",
                        "LuaAppRateLimitedErrorCounter",
                    ),
                    ("LuaErrorsInfluxSeries", "LuaErrors"),
                    ("LuaAppThumbnailsApiRetryTimeMultiplier", "2"),
                    ("LuaAppGameDetailsRefreshIntervalInSeconds", "60"),
                    ("LuaAppsDiagPageLoadTimeGames", "LuaAppPageLoadGames"),
                    ("LuaAppsDiagPageLoadTimeHome", "LuaAppPageLoadHome"),
                    ("ErrorUploadToBacktraceLuaAppToken", ""),
                    ("ErrorUploadToBacktraceBaseUrl", ""),
                ] {
                    flags.define(
                        name.to_owned(),
                        crate::flags::FlagValue::String(value.to_owned()),
                    );
                }
                // The desktop client runs the consolidated in-experience chat
                // on the engine's text-chat pipeline: saved chat settings,
                // the engine bubble surface, per-bubble customization and the
                // input-bar autocomplete configuration are all available.
                for feature in [
                    "TextChatServiceSettingsSaved",
                    "EnableDisplayBubble",
                    "EnablePerBubbleCustomization",
                    "EnableChatInputBarConfigurationAutocompleteEnabled",
                ] {
                    flags.set_engine_feature(feature.to_owned(), true);
                }
                flags
            },
            gui_focused: false,
            local_storage: HashMap::new(),
            pending_web_callbacks: VecDeque::new(),
            message_subscriptions: Vec::new(),
            next_message_subscription: 0,
            last_messages: HashMap::new(),
            protocol_handlers: HashMap::new(),
            mem_storage_bindings: HashMap::new(),
            next_mem_storage_binding: 0,
            published_messages: VecDeque::new(),
            pending_lua_url: None,
            lua_url_listening: false,
            last_lua_url: None,
            callback_core: false,
            localization_tables: HashMap::new(),
            core_localization_tables: Vec::new(),
            locale: "en-us".to_owned(),
            system_locale: "en-us".to_owned(),
            forced_play_mode_locale: None,
            mem_storage: HashMap::new(),
            get_core_callbacks: HashMap::new(),
            set_core_callbacks: HashMap::new(),
            badge_store: None,
            protected_instances: HashSet::new(),
            callback_values: HashMap::new(),
            callback_core_owners: HashMap::new(),
            legacy_tweens: HashMap::new(),
            legacy_tween_owners: HashMap::new(),
            page_sort_functions: HashMap::new(),
            unimplemented_methods: HashMap::new(),
            instance_metatables: HashMap::new(),
            explicit_world_pivots: HashSet::new(),
            persistent_players: HashMap::new(),
        })
    }

    pub(crate) fn next_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }

    /// The generation depth of the currently running thread, or zero outside
    /// Luau.
    pub(crate) fn current_depth(&self) -> u32 {
        self.active
            .last()
            .and_then(|thread| self.threads.get(thread))
            .map_or(0, |thread| thread.depth)
    }

    pub(crate) fn current_thread(&self) -> Option<u64> {
        self.active.last().copied()
    }

    /// The script that owns the currently running chunk.
    pub(crate) fn current_script(&self) -> Option<Ref> {
        self.active
            .last()
            .and_then(|thread| self.threads.get(thread))
            .and_then(|thread| thread.script)
    }

    /// Whether the currently running chunk belongs to a core script.
    pub(crate) fn is_core_script_current(&self) -> bool {
        if self.callback_core {
            return true;
        }
        if let Some(thread) = self
            .active
            .last()
            .and_then(|thread| self.threads.get(thread))
        {
            return thread.core;
        }
        self.current_script()
            .is_some_and(|script| self.script_core.contains(&script))
    }

    /// The stored source of a core module, preferring compiled bytes.
    pub(crate) fn source_for(&self, instance: &Instance) -> crate::corescript::CoreScriptSource {
        match self.module_bytecode.get(&instance.referent()) {
            Some(bytes) => crate::corescript::CoreScriptSource::Bytecode(bytes.clone()),
            None => crate::corescript::CoreScriptSource::Text(self.source_of(instance)),
        }
    }

    /// Whether `instance` or any ancestor is protected from place scripts.
    pub(crate) fn is_protected(&self, instance: &rbx_dom::Instance) -> bool {
        if self.protected_instances.is_empty() {
            return false;
        }
        let mut current = Some(instance.clone());
        while let Some(node) = current {
            if self.protected_instances.contains(&node.referent()) {
                return true;
            }
            current = node.parent();
        }
        false
    }

    /// Reads the effective `SignalBehavior` value of the workspace.
    pub(crate) fn signal_behavior(&self) -> u32 {
        let Some(workspace) = &self.workspace else {
            return 0;
        };
        let stored = self
            .dom
            .instance(workspace.referent())
            .and_then(|workspace| workspace.get_property("SignalBehavior"));
        match stored {
            Some(Variant::Enum(EnumValue(value))) => value,
            Some(Variant::Int32(value)) => value.max(0) as u32,
            _ => self
                .metadata
                .default_property("Workspace", "SignalBehavior")
                .and_then(|value| match value {
                    Variant::Enum(EnumValue(value)) => Some(value),
                    _ => None,
                })
                .unwrap_or(0),
        }
    }

    /// The stored `Source` of a `LuaSourceContainer`, or an empty string.
    pub(crate) fn source_of(&self, instance: &Instance) -> String {
        match instance.get_property("Source") {
            Some(Variant::ProtectedString(source)) => source.0,
            Some(Variant::String(source)) => source,
            _ => String::new(),
        }
    }

    /// The effective `RunContext` value of a `BaseScript`.
    pub(crate) fn run_context(&self, instance: &Instance) -> u32 {
        match instance.get_property("RunContext") {
            Some(Variant::Enum(EnumValue(value))) => value,
            Some(Variant::Int32(value)) => value.max(0) as u32,
            _ => 0,
        }
    }

    /// Whether a script's logical enabled state is true.
    pub(crate) fn script_enabled(&self, referent: Ref) -> bool {
        if let Some(state) = self.script_states.get(&referent) {
            return state.enabled;
        }
        if let Some(instance) = self.dom.instance(referent)
            && let Some(Variant::Bool(disabled)) = instance.get_property("Disabled")
        {
            return !disabled;
        }
        true
    }

    /// The runtime record for a script, creating the default one.
    pub(crate) fn script_runtime(&mut self, referent: Ref) -> &mut ScriptRuntime {
        if !self.script_states.contains_key(&referent) {
            let enabled = self.script_enabled(referent);
            self.script_states.insert(
                referent,
                ScriptRuntime {
                    enabled,
                    ..ScriptRuntime::default()
                },
            );
        }
        self.script_states
            .get_mut(&referent)
            .expect("runtime was just inserted")
    }

    /// Resolves an instance by reference.
    pub(crate) fn instance(&self, referent: Ref) -> Option<Instance> {
        self.dom.instance(referent)
    }
}

/// One script context: a Luau VM plus its engine state.
pub struct ScriptContext {
    lua: Lua,
    state: Rc<RefCell<HostState>>,
}

impl std::fmt::Debug for ScriptContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScriptContext")
            .field("kind", &self.state.borrow().kind)
            .field("time", &self.state.borrow().time)
            .finish_non_exhaustive()
    }
}

/// A [`ClassRegistry`] adapter for a shared [`ScriptMetadata`].
struct MetadataRegistry(Rc<dyn ScriptMetadata>);

impl ClassRegistry for MetadataRegistry {
    fn is_known(&self, class: &str) -> bool {
        self.0.is_known(class)
    }

    fn inherits(&self, class: &str, base: &str) -> bool {
        self.0.inherits(class, base)
    }

    fn is_creatable(&self, class: &str) -> bool {
        self.0.is_creatable(class)
    }

    fn is_service(&self, class: &str) -> bool {
        self.0.is_service(class)
    }

    fn default_name(&self, class: &str) -> String {
        self.0.default_name(class)
    }

    fn property_registry(&self) -> Option<&dyn rbx_dom::PropertyRegistry> {
        self.0.property_registry()
    }
}

impl ScriptContext {
    /// Creates a context over an existing instance tree.
    ///
    /// `metadata` must answer the same class facts used to build `dom`; the
    /// host consults it for defaults and enums.
    pub fn new(
        kind: ScriptContextKind,
        dom: Dom,
        metadata: Rc<dyn ScriptMetadata>,
    ) -> Result<Self, ScriptError> {
        let state = Rc::new(RefCell::new(HostState::new(kind, dom, metadata)?));
        let lua = Lua::new();
        globals::install(&lua, &state)?;
        state.borrow_mut().lua = Some(lua.clone());
        install_emission_observer(&state);
        Ok(Self { lua, state })
    }

    /// Creates a context with an empty instance tree.
    pub fn with_metadata(
        kind: ScriptContextKind,
        metadata: Rc<dyn ScriptMetadata>,
    ) -> Result<Self, ScriptError> {
        let registry = MetadataRegistry(Rc::clone(&metadata));
        let dom = Dom::new(registry);
        Self::new(kind, dom, metadata)
    }

    /// The context kind.
    pub fn kind(&self) -> ScriptContextKind {
        self.state.borrow().kind
    }

    /// Whether `class`.`member` resolves to the generic not-implemented
    /// placeholder rather than a dedicated implementation.
    ///
    /// The answer becomes definitive once a script has looked the member up;
    /// the placeholder is created lazily. Coverage tooling uses this after
    /// walking the reflection database to report how much of the script API
    /// has real behaviour behind it.
    pub fn member_unimplemented(&self, class: &str, member: &str) -> bool {
        crate::api::member_unimplemented(&self.state, class, member)
    }

    /// The client's local player, as reported by the installed network
    /// service. Always `None` on a server.
    pub fn local_player(&self) -> Option<Ref> {
        let state = self.state.borrow();
        state
            .network
            .as_ref()
            .and_then(|service| service.borrow().local_player())
    }

    /// The `DataModel` root.
    pub fn data_model(&self) -> Instance {
        self.state.borrow().data_model.clone()
    }

    /// The instance tree the context is bound to.
    ///
    /// Integration code uses this to build service providers over the same
    /// tree, for example a physics world mirror.
    pub fn dom(&self) -> Rc<Dom> {
        Rc::clone(&self.state.borrow().dom)
    }

    /// Installs or replaces the physics provider used by `Workspace` queries
    /// and derived `BasePart` properties.
    ///
    /// Without a provider those members raise the typed
    /// [`crate::WorldQueryError::NoProvider`] error.
    pub fn set_world_provider(&mut self, provider: Rc<RefCell<dyn WorldQueries>>) {
        self.state.borrow_mut().world = Some(provider);
    }

    /// Removes the physics provider, so world members raise the missing
    /// provider error again.
    pub fn clear_world_provider(&mut self) {
        self.state.borrow_mut().world = None;
    }

    /// Installs or replaces the physics step hook run at the frame's physics
    /// row.
    ///
    /// The hook advances the physics world and returns the tree writes, fall
    /// plane removals and touch transitions the host applies before
    /// `PostSimulation`. Without one the frame runs no physics.
    pub fn set_physics_step(&mut self, step: Rc<RefCell<dyn crate::PhysicsStep>>) {
        self.state.borrow_mut().physics = Some(step);
    }

    /// Removes the physics step hook.
    pub fn clear_physics_step(&mut self) {
        self.state.borrow_mut().physics = None;
    }

    /// Installs or replaces the tween and animation provider used by
    /// `TweenService` and `Animator`.
    ///
    /// Without a provider those members raise the typed
    /// [`crate::AnimError::NoProvider`] error and animation updates are
    /// skipped.
    pub fn set_anim_provider(&mut self, provider: Rc<RefCell<dyn crate::AnimProvider>>) {
        self.state.borrow_mut().anim = Some(provider);
    }

    /// Removes the tween and animation provider.
    pub fn clear_anim_provider(&mut self) {
        self.state.borrow_mut().anim = None;
    }

    /// Installs or replaces the `Humanoid` and player character service.
    ///
    /// Without a service, character methods are not exposed: their names are
    /// not valid instance members. Ordinary `Humanoid` properties still use
    /// the stored-property path.
    pub fn set_character_service(&mut self, service: Rc<RefCell<dyn crate::CharacterService>>) {
        self.state.borrow_mut().character = Some(service);
    }

    /// Removes the character service.
    pub fn clear_character_service(&mut self) {
        self.state.borrow_mut().character = None;
    }

    /// Installs or replaces the terrain provider used by `Terrain` methods.
    ///
    /// Without a provider the `Terrain` methods are not exposed as instance
    /// members.
    pub fn set_terrain_provider(&mut self, provider: Rc<RefCell<dyn crate::TerrainProvider>>) {
        self.state.borrow_mut().terrain = Some(provider);
    }

    /// Removes the terrain provider.
    pub fn clear_terrain_provider(&mut self) {
        self.state.borrow_mut().terrain = None;
    }

    /// Installs or replaces the network service used by remote members and the
    /// `Players` service.
    ///
    /// Without a service, calling a remote method or reading the local player
    /// reports [`crate::NetworkError::NoService`]; the network signals simply
    /// never fire.
    pub fn set_network_service(&mut self, service: Rc<RefCell<dyn crate::NetworkService>>) {
        self.state.borrow_mut().network = Some(service);
    }

    /// Removes the network service.
    pub fn clear_network_service(&mut self) {
        self.state.borrow_mut().network = None;
    }

    /// Installs or replaces the audio service used by sound members and the
    /// frame's audio row.
    ///
    /// Without a service, `Sound` and the advanced audio graph expose only
    /// their stored properties; audio methods and events are absent.
    pub fn set_audio_service(&mut self, service: Rc<RefCell<dyn crate::AudioService>>) {
        self.state.borrow_mut().audio = Some(service);
    }

    /// Removes the audio service.
    pub fn clear_audio_service(&mut self) {
        self.state.borrow_mut().audio = None;
    }

    /// Installs or replaces the effect-method backend used by
    /// `ParticleEmitter:Emit`/`Clear`, `Beam:SetTextureOffset` and
    /// `Trail:Clear`.
    ///
    /// Without one, those members are absent from the effect instances.
    pub fn set_effect_service(&mut self, service: Rc<RefCell<dyn crate::EffectService>>) {
        self.state.borrow_mut().effects = Some(service);
    }

    /// Removes the effect-method backend.
    pub fn clear_effect_service(&mut self) {
        self.state.borrow_mut().effects = None;
    }

    /// Installs or replaces the content backend used by `ContentProvider` and
    /// `InsertService`.
    ///
    /// Without one, content methods and status properties are absent and
    /// `InsertService:LoadAsset` reports that the asset could not be loaded.
    pub fn set_content_service(&mut self, service: Rc<RefCell<dyn crate::ContentService>>) {
        self.state.borrow_mut().content = Some(service);
    }

    /// Removes the content backend.
    pub fn clear_content_service(&mut self) {
        self.state.borrow_mut().content = None;
    }

    /// Runs one content phase: applies the service's status events and resumes
    /// every content call whose snapshot is now terminal.
    ///
    /// The caller drives this once per frame before the scheduler frame, at
    /// the content phase point of `docs/spec/frame-pipeline.md`.
    pub fn run_content_phase(&mut self) {
        let _ = crate::content::run_phase(&self.lua, &self.state);
    }

    /// The content backend, when one is installed.
    pub fn content_service(&self) -> Option<Rc<RefCell<dyn crate::ContentService>>> {
        self.state.borrow().content.clone()
    }

    /// Installs or replaces the server data-service runtime.
    ///
    /// The runtime provides the DataStore, MemoryStore, Messaging, HTTP,
    /// Teleport and Marketplace backends. Without one, every service method
    /// reports that the backend is not installed.
    pub fn set_service_runtime(&mut self, runtime: Rc<dyn crate::ServiceRuntime>) {
        self.state.borrow_mut().services = Some(runtime);
    }

    /// Removes the server data-service runtime.
    pub fn clear_service_runtime(&mut self) {
        self.state.borrow_mut().services = None;
    }

    /// The installed server data-service runtime, when one exists.
    pub fn service_runtime(&self) -> Option<Rc<dyn crate::ServiceRuntime>> {
        self.state.borrow().services.clone()
    }

    /// Runs the shutdown sequence described by the server-services spec.
    ///
    /// `reason` is the numeric `Enum.CloseReason` passed to callbacks. The
    /// sequence starts every `BindToClose` callback, waits up to the runtime's
    /// shutdown budget, then fires `Players.PlayerRemoving` and stops scripts.
    pub fn shutdown(&mut self, reason: u32) {
        let _ = crate::services_api::shutdown(&self.lua, &self.state, reason);
    }

    /// Installs or replaces the client input provider.
    ///
    /// The provider owns the platform-neutral event queue, the input service
    /// and the GUI hit tester. Without one, `UserInputService` and
    /// `ContextActionService` members raise the wrong-context error and the
    /// input frame phase does nothing.
    pub fn set_input_provider(&mut self, provider: Rc<dyn crate::InputProvider>) {
        let data_model = self.state.borrow().data_model.clone();
        let service = data_model
            .get_service("UserInputService")
            .ok()
            .flatten()
            .map(|service| service.referent());
        self.state.borrow().dom.drain_events();
        let mut state = self.state.borrow_mut();
        state.input = Some(provider);
        state.input_service = service;
    }

    /// Removes the input provider, so input members raise the wrong-context
    /// error again.
    pub fn clear_input_provider(&mut self) {
        let mut state = self.state.borrow_mut();
        state.input = None;
        state.input_service = None;
    }

    /// Installs the GUI interaction provider used by `TextBox` focus methods
    /// and `GuiService.SelectedObject`.
    pub fn set_gui_interaction(&mut self, provider: Rc<dyn crate::gui_api::GuiInteraction>) {
        self.state.borrow_mut().gui = Some(provider);
    }

    /// Installs the camera projection provider behind the `Camera`
    /// screen-space methods.
    pub fn set_camera_projection(&mut self, provider: Rc<dyn crate::CameraProjection>) {
        self.state.borrow_mut().camera = Some(provider);
    }

    /// Removes the camera projection provider, so the `Camera` screen-space
    /// methods raise the missing-provider error again.
    pub fn clear_camera_projection(&mut self) {
        self.state.borrow_mut().camera = None;
    }

    /// Installs the resolved style cascade behind `Instance:GetStyled`.
    pub fn set_styled_value_provider(
        &mut self,
        provider: Rc<dyn crate::style_api::StyledValueProvider>,
    ) {
        self.state.borrow_mut().styled = Some(provider);
    }

    /// Installs the font engine behind `TextService:GetTextSize` and
    /// `GetTextBoundsAsync`.
    ///
    /// The same provider measures GUI layout and draws the glyphs, so a
    /// script's measured extent and the rendered label agree.
    pub fn set_text_measure(&mut self, provider: Rc<dyn crate::TextMeasure>) {
        self.state.borrow_mut().text_measure = Some(provider);
    }

    /// Removes the font engine, so text measurement falls back to the
    /// deterministic estimate.
    pub fn clear_text_measure(&mut self) {
        self.state.borrow_mut().text_measure = None;
    }

    /// Installs the provider that computes `TextBounds` when a script reads
    /// it.
    ///
    /// A host that lays out text installs the same layout engine it renders
    /// with; without a provider the last value written by the GUI sync is
    /// returned.
    pub fn set_text_bounds_provider(&mut self, provider: Rc<dyn crate::TextBoundsProvider>) {
        self.state.borrow_mut().text_bounds = Some(provider);
    }

    /// Removes the on-demand `TextBounds` provider.
    pub fn clear_text_bounds_provider(&mut self) {
        self.state.borrow_mut().text_bounds = None;
    }

    /// Installs the app shell's engine-only web transport.
    ///
    /// The player app host supplies it; a game client leaves it unset and the
    /// app-core web members keep their typed offline answer.
    pub fn set_web_api(&mut self, api: Rc<dyn crate::web_api::WebApi>) {
        self.state.borrow_mut().web_api = Some(api);
    }

    /// Removes the app web transport, restoring the typed offline answers.
    pub fn clear_web_api(&mut self) {
        self.state.borrow_mut().web_api = None;
    }

    /// The installed app web transport, when any.
    pub fn web_api(&self) -> Option<Rc<dyn crate::web_api::WebApi>> {
        self.state.borrow().web_api.clone()
    }

    /// Installs the client core UI registry behind `GuiService` and
    /// `StarterGui`'s core members.
    pub fn set_core_gui_service(&mut self, provider: Rc<dyn crate::CoreGuiService>) {
        self.state.borrow_mut().core_gui = Some(provider);
    }

    /// Removes the core UI registry, so the core members raise the
    /// wrong-context error again.
    pub fn clear_core_gui_service(&mut self) {
        self.state.borrow_mut().core_gui = None;
    }

    /// The installed core UI registry, when any.
    pub fn core_gui_service(&self) -> Option<Rc<dyn crate::CoreGuiService>> {
        self.state.borrow().core_gui.clone()
    }

    /// Marks a script as part of the protected core UI set.
    ///
    /// Core scripts start before place scripts, bind `ContextActionService`
    /// actions above the public priority band, may delete or reparent protected
    /// instances, and may call `GuiService:SetTopbarInset`.
    pub fn mark_core_script(&mut self, script: &Instance) {
        let mut state = self.state.borrow_mut();
        state.core_scripts.insert(script.referent());
        state.script_core.insert(script.referent());
    }

    /// Supplies the engine-held core-script registry.
    pub fn set_core_script_registry<I>(&mut self, sources: I)
    where
        I: IntoIterator<Item = (String, crate::corescript::CoreScriptSource)>,
    {
        crate::corescript::install_registry(&self.state, sources.into_iter().collect());
    }

    /// Registers compiled Luau bytes for a module instance.
    pub fn set_module_bytecode(&mut self, module: &Instance, bytes: Vec<u8>) {
        self.state
            .borrow_mut()
            .module_bytecode
            .insert(module.referent(), bytes);
    }

    /// Queues an engine-owned core `ModuleScript` to start at the next boot.
    pub fn queue_core_script_start(&mut self, script: &Instance) {
        let mut state = self.state.borrow_mut();
        state.core_scripts.insert(script.referent());
        state.script_core.insert(script.referent());
        state.pending_core_starts.push(script.referent());
    }

    /// Sets a fast-flag override from engine settings.
    pub fn set_flag_override(&mut self, name: &str, value: rbx_variant::Variant) {
        if let Some(value) = crate::flags::FlagValue::from_variant(&value) {
            self.state
                .borrow_mut()
                .flags
                .set_override(name.to_owned(), value);
        }
    }

    /// Sets an engine feature gate.
    pub fn set_engine_feature(&mut self, name: &str, enabled: bool) {
        self.state
            .borrow_mut()
            .flags
            .set_engine_feature(name.to_owned(), enabled);
    }

    /// Sets the client's Roblox locale, mirrored as the system locale.
    ///
    /// Locale identifiers are normalized to lowercase with hyphens, so
    /// `pt_BR` and `pt-br` select the same translations.
    pub fn set_locale(&mut self, locale: impl AsRef<str>) {
        let locale = rbx_services::localization::normalize_locale(locale.as_ref());
        let mut state = self.state.borrow_mut();
        state.system_locale = locale.clone();
        state.locale = locale;
    }

    /// The client's current Roblox locale.
    pub fn locale(&self) -> String {
        self.state.borrow().locale.clone()
    }

    /// Installs the core localization tables under `LocalizationService`.
    ///
    /// Each table becomes a `LocalizationTable` instance with its source
    /// locale and serialized `Contents`, exactly as the InExperience patch
    /// attaches `CoreScriptLocalization` and `CoreScriptLocalizationTrimmed`.
    /// Existing tables with the same name are updated in place.
    pub fn install_core_localizations(
        &mut self,
        tables: Vec<rbx_services::localization::LocalizationTableData>,
    ) -> Result<(), ScriptError> {
        let (dom, data_model) = {
            let state = self.state.borrow();
            (std::rc::Rc::clone(&state.dom), state.data_model.clone())
        };
        let Some(service) = data_model.get_service("LocalizationService")? else {
            return Ok(());
        };
        let mut referents = Vec::new();
        for table in tables {
            let existing = service.children().into_iter().find(|child| {
                child.class_name() == "LocalizationTable" && child.name() == table.name
            });
            let instance = match existing {
                Some(instance) => instance,
                None => dom.new_instance_with_parent("LocalizationTable", Some(&service))?,
            };
            instance.set_name(&table.name)?;
            instance.load_property("Archivable", rbx_variant::Variant::Bool(false))?;
            instance.load_property(
                "SourceLocaleId",
                rbx_variant::Variant::String(table.source_locale.clone()),
            )?;
            let contents = rbx_services::localization::contents_from_entries(&table.entries);
            instance.load_property("Contents", rbx_variant::Variant::String(contents))?;
            self.state
                .borrow_mut()
                .localization_tables
                .insert(instance.referent(), std::rc::Rc::new(table.entries));
            referents.push(instance.referent());
        }
        self.state.borrow_mut().core_localization_tables = referents;
        Ok(())
    }

    /// Marks the local client settings as applied, for `IsSFFlagsLoaded`.
    pub fn set_sfflags_loaded(&mut self, loaded: bool) {
        self.state.borrow_mut().flags.set_loaded(loaded);
    }

    /// Applies the client's application settings and command-line overrides.
    ///
    /// The values are installed before the first script runs, so
    /// `DefineFastFlag` sees the server value on its first read. `loaded` is
    /// the `IsSFFlagsLoaded` answer for this context.
    pub fn apply_client_settings(&mut self, settings: &crate::client_settings::ClientSettings) {
        settings.apply_to(&mut self.state.borrow_mut().flags);
    }

    /// Nominates the local app user and records its Level-1 session.
    ///
    /// The app's `LocalPlayerManager` reads the user id back through
    /// `SessionService`; the native client seeds that session before the app
    /// starts. An embedding host that creates its own local player uses this
    /// to keep the two identities in sync.
    pub fn set_local_user_id(&mut self, user_id: Option<i64>) {
        self.state.borrow_mut().set_local_user_identity(user_id);
    }

    /// Sets one persisted app item, as the native client does when it
    /// restores the signed-in user before the shell starts.
    pub fn set_local_storage_item(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.state
            .borrow_mut()
            .local_storage
            .insert(key.into(), value.into());
    }

    /// The host's local user id, when one was nominated.
    pub fn local_user_id(&self) -> Option<i64> {
        self.state.borrow().local_user_id
    }

    /// Stores one `MemStorageService` item, as the native shell does before it
    /// raises an event to the app.
    pub fn set_mem_storage_item(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.state
            .borrow_mut()
            .mem_storage
            .insert(key.into(), value.into());
    }

    /// Fires one `MemStorageService` event and stores its value.
    ///
    /// Bound callbacks run in registration order with the value as their only
    /// argument. Errors are reported to the caller; one failing callback does
    /// not suppress the remaining ones.
    pub fn fire_mem_storage(
        &mut self,
        key: &str,
        value: impl Into<String> + Clone,
    ) -> Result<(), ScriptError> {
        let value = value.into();
        self.state
            .borrow_mut()
            .mem_storage
            .insert(key.to_owned(), value.clone());
        let callbacks: Vec<(u64, Function)> = {
            let state = self.state.borrow();
            state
                .mem_storage_bindings
                .get(key)
                .map(|bindings| bindings.to_vec())
                .unwrap_or_default()
        };
        for (id, callback) in callbacks {
            if !self
                .state
                .borrow()
                .mem_storage_bindings
                .get(key)
                .is_some_and(|bindings| bindings.iter().any(|(bound, _)| *bound == id))
            {
                continue;
            }
            callback
                .call::<()>(value.clone())
                .map_err(ScriptError::from)?;
        }
        Ok(())
    }

    /// Generates a GUID in the same shape as `HttpService:GenerateGUID(false)`.
    pub fn generate_guid(&self) -> String {
        crate::services_api::generate_guid(self.state.borrow().time)
    }

    /// Creates a session and stores metadata the native client seeds before
    /// the app shell starts.
    pub fn set_session_metadata(
        &mut self,
        session: impl Into<String>,
        key: impl Into<String>,
        value: impl Into<String>,
    ) {
        let session = session.into();
        self.state
            .borrow_mut()
            .sessions
            .entry(session)
            .or_default()
            .insert(key.into(), value.into());
    }

    /// Creates a Lua table for a host-to-script message payload.
    pub fn create_table(&self) -> mlua::Result<Table> {
        self.lua.create_table()
    }

    /// Delivers one MessageBus message to the subscribers of `message`.
    ///
    /// The native client's bus calls each subscriber in the publishing frame;
    /// a subscriber may disconnect itself, and later subscribers still run.
    /// Returns how many callbacks ran.
    pub fn publish_message(
        &mut self,
        message: &str,
        payload: &Table,
    ) -> Result<usize, ScriptError> {
        self.state
            .borrow_mut()
            .last_messages
            .insert(message.to_owned(), payload.clone());
        let subscriptions: Vec<(u64, Function, bool)> = {
            let state = self.state.borrow();
            state
                .message_subscriptions
                .iter()
                .filter(|subscription| subscription.message == message)
                .map(|subscription| {
                    (
                        subscription.id,
                        subscription.callback.clone(),
                        subscription.once,
                    )
                })
                .collect()
        };
        let mut delivered = 0usize;
        for (id, callback, once) in subscriptions {
            if once {
                self.state
                    .borrow_mut()
                    .message_subscriptions
                    .retain(|subscription| subscription.id != id);
            }
            self.state.borrow_mut().callback_core = true;
            let result = callback.call::<()>(payload.clone());
            self.state.borrow_mut().callback_core = false;
            match result {
                Ok(()) => delivered += 1,
                Err(error) => {
                    let message = error.to_string();
                    self.state.borrow_mut().errors.push(crate::ErrorRecord {
                        message: message.clone(),
                        trace: message,
                        script: None,
                    });
                }
            }
        }
        Ok(delivered)
    }

    /// How many live subscribers one `MessageBusService` message has.
    pub fn message_subscription_count(&self, message: &str) -> usize {
        self.state
            .borrow()
            .message_subscriptions
            .iter()
            .filter(|subscription| subscription.message == message)
            .count()
    }

    /// Drains the messages Lua published through `MessageBusService`.
    ///
    /// The app's native shell answers these outside the VM: the embedding host
    /// takes each `(message, payload)` pair and publishes its response.
    pub fn take_published_messages(&mut self) -> Vec<(String, Table)> {
        self.state
            .borrow_mut()
            .published_messages
            .drain(..)
            .collect()
    }

    /// Delivers one URL to the app's `LinkingService.OnLuaUrl` listeners.
    ///
    /// A URL delivered before the app calls `StartLuaUrlDelivery` is held for
    /// that call, matching the native client's startup deep-link path. Returns
    /// whether the event fired rather than being parked.
    pub fn deliver_lua_url(
        &mut self,
        url: &str,
        attribution_url: Option<&str>,
    ) -> Result<bool, ScriptError> {
        self.state.borrow_mut().last_lua_url = Some(url.to_owned());
        if !self.state.borrow().lua_url_listening {
            self.state.borrow_mut().pending_lua_url =
                Some((url.to_owned(), attribution_url.map(str::to_owned)));
            return Ok(false);
        }
        let service = self
            .state
            .borrow()
            .data_model
            .get_service("LinkingService")?
            .ok_or_else(|| ScriptError::Lua("the DataModel has no LinkingService".to_owned()))?;
        let mut args = vec![
            mlua::Value::Nil,
            mlua::Value::String(self.lua.create_string(url)?),
        ];
        if let Some(attribution) = attribution_url {
            args.push(mlua::Value::String(self.lua.create_string(attribution)?));
        }
        crate::signal_api::fire_named(
            &self.lua,
            &self.state,
            service.referent(),
            "OnLuaUrl",
            args,
        )?;
        Ok(true)
    }

    /// The URL patterns registered through `LinkingService`.
    ///
    /// Registration is recorded for diagnostics and tests; the host can
    /// deliver a URL separately with [`ScriptContext::dispatch_lua_url`].
    pub fn registered_lua_urls(&self) -> Vec<LuaUrlRegistration> {
        self.state
            .borrow()
            .linking_urls
            .iter()
            .map(|(registration, _)| registration.clone())
            .collect()
    }

    /// Delivers one deep link to the first matching `LinkingService`
    /// registration with a callback.
    ///
    /// Returns the pattern that accepted the URL. The callback receives the
    /// URL as its only argument, matching the Lua registration API.
    pub fn dispatch_lua_url(&mut self, url: &str) -> Result<Option<String>, ScriptError> {
        let candidates: Vec<(String, Function)> = {
            let state = self.state.borrow();
            state
                .linking_urls
                .iter()
                .filter_map(|(registration, callback)| {
                    callback
                        .clone()
                        .map(|callback| (registration.url.clone(), callback))
                })
                .collect()
        };
        if candidates.is_empty() {
            return Ok(None);
        }
        // `LinkingService` URL patterns are Lua patterns, not globs.
        let matcher = {
            let globals = self.lua.globals();
            let string: mlua::Table = globals
                .get("string")
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
            string
                .get::<mlua::Function>("match")
                .map_err(|error| ScriptError::Lua(error.to_string()))?
        };
        for (pattern, callback) in candidates {
            let hit = matcher
                .call::<mlua::Value>((url.to_owned(), pattern.clone()))
                .map_err(|error| ScriptError::Lua(error.to_string()))?;
            if matches!(hit, mlua::Value::Nil) {
                continue;
            }
            self.state.borrow_mut().callback_core = true;
            let result = callback.call::<()>(url.to_owned());
            self.state.borrow_mut().callback_core = false;
            result.map_err(|error| ScriptError::Lua(error.to_string()))?;
            return Ok(Some(pattern));
        }
        Ok(None)
    }

    /// Protects an instance and its descendants from place-script deletion
    /// and reparenting.
    pub fn protect_subtree(&mut self, root: &Instance) {
        let mut referents = vec![root.referent()];
        referents.extend(root.descendants().iter().map(Instance::referent));
        self.state
            .borrow_mut()
            .protected_instances
            .extend(referents);
    }

    /// Whether the currently running chunk is a marked core script.
    pub fn is_core_script_current(&self) -> bool {
        self.state.borrow().is_core_script_current()
    }

    /// Compiles `source` in this context's Luau VM without running it.
    ///
    /// The core UI loader uses this to reject an external file before any
    /// script starts, so a broken file cannot partially install a set.
    pub fn compile_source(&self, name: &str, source: &str) -> Result<(), ScriptError> {
        self.lua
            .load(source)
            .set_name(name)
            .into_function()
            .map(|_| ())
            .map_err(|error| ScriptError::Lua(error.to_string()))
    }

    /// Delivers the GUI-object signals translated for one input batch.
    ///
    /// The signals fire through the normal named-event path, so the
    /// workspace signal behaviour applies, then the tree occurrences caused
    /// by the same batch are flushed and deferred work is drained.
    pub fn dispatch_gui_signals(
        &mut self,
        signals: Vec<crate::gui_api::GuiSignal>,
    ) -> Result<(), ScriptError> {
        crate::gui_api::dispatch(&self.lua, &self.state, signals)?;
        flush(&self.lua, &self.state)?;
        drain_workpoint(&self.lua, &self.state)
    }

    /// Fires the style-property signals for the properties a style rebuild
    /// changed.
    ///
    /// Each changed instance receives one argument-less
    /// `StyledPropertiesChanged`; `GetStyledPropertyChangedSignal(property)`
    /// receives one occurrence per changed property. Domains that are no
    /// longer in the tree are skipped.
    pub fn fire_styled_changes(&mut self, changes: &[(Ref, String)]) -> Result<(), ScriptError> {
        if changes.is_empty() {
            return Ok(());
        }
        let mut seen_instances: HashSet<Ref> = HashSet::new();
        let mut seen_properties: HashSet<(Ref, String)> = HashSet::new();
        for (referent, property) in changes {
            if self.state.borrow().instance(*referent).is_none() {
                continue;
            }
            if seen_instances.insert(*referent) {
                crate::signal_api::fire_named(
                    &self.lua,
                    &self.state,
                    *referent,
                    crate::style_api::STYLED_PROPERTIES_CHANGED,
                    Vec::new(),
                )?;
            }
            if seen_properties.insert((*referent, property.clone())) {
                let name = crate::style_api::styled_property_signal_name(property);
                crate::signal_api::fire_named(
                    &self.lua,
                    &self.state,
                    *referent,
                    &name,
                    Vec::new(),
                )?;
            }
        }
        flush(&self.lua, &self.state)?;
        drain_workpoint(&self.lua, &self.state)
    }

    /// Every network receive or send failure recorded so far.
    ///
    /// Script errors from a remote call are raised on the calling thread and
    /// are not recorded here; this list holds failures of the underlying
    /// transport that the frame loop could not attribute to one call.
    pub fn network_errors(&self) -> Vec<crate::NetworkError> {
        self.state.borrow().network_errors.clone()
    }

    /// Every captured `print` and `warn` record, in order.
    pub fn output(&self) -> Vec<OutputRecord> {
        self.state.borrow().output.clone()
    }

    /// Every captured uncaught-error record, in order.
    pub fn errors(&self) -> Vec<ErrorRecord> {
        self.state.borrow().errors.clone()
    }

    /// The captured `print` text, one line per `print` call.
    pub fn printed_lines(&self) -> Vec<String> {
        self.state
            .borrow()
            .output
            .iter()
            .filter(|record| record.kind == crate::error::OutputKind::Print)
            .map(|record| record.text.clone())
            .collect()
    }

    /// The simulated clock in seconds.
    pub fn time(&self) -> f64 {
        self.state.borrow().time
    }

    /// The stored `Source` of a container, for host tooling and tests.
    pub fn source_of(&self, instance: &Instance) -> String {
        self.state.borrow().source_of(instance)
    }

    /// Runs the initial resumption point: queues a start job for every
    /// eligible enabled script in preorder and drains the work queues.
    pub fn boot(&mut self) {
        if self.state.borrow().booted {
            return;
        }
        crate::textchat::initialize(&self.state);
        {
            let mut host = self.state.borrow_mut();
            if host.booted {
                return;
            }
            host.booted = true;
            for script in std::mem::take(&mut host.pending_core_starts) {
                host.deferred
                    .push_back(DeferredJob::StartCoreScript { script });
            }
            let mut scripts = initial_scripts(&host);
            // Core UI modules start before every place script. The sort is
            // stable, so each group keeps its tree order.
            scripts.sort_by_key(|(script, _)| !host.core_scripts.contains(script));
            for (script, epoch) in scripts {
                host.deferred
                    .push_back(DeferredJob::StartScript { script, epoch });
            }
        }
        let _ = drain_workpoint(&self.lua, &self.state);
    }

    /// Displays a system message in one of the default text-chat channels.
    ///
    /// The client chat UI renders the message in its log. The player host
    /// uses this for the translation first-run notice, which the pinned
    /// desktop client keeps in the log instead of a floating bubble.
    ///
    /// Returns `false` when the context is not a client, the service is
    /// absent, or the named channel does not exist.
    pub fn display_system_message(&self, channel_name: &str, text: &str) -> bool {
        if self.state.borrow().kind != ScriptContextKind::Client {
            return false;
        }
        let Ok(Some(service)) = self
            .state
            .borrow()
            .data_model
            .find_service("TextChatService")
        else {
            return false;
        };
        let Some(channel) = service
            .children()
            .into_iter()
            .find(|child| child.class_name() == "TextChannel" && child.name() == channel_name)
        else {
            return false;
        };
        crate::textchat::display_system_message(
            &self.lua,
            &self.state,
            &channel,
            text.to_owned(),
            String::new(),
        )
        .is_ok()
    }

    /// Whether a script has a live thread.
    ///
    /// A script is started once; a host that inserts a `LocalScript` into a
    /// character after boot uses this to avoid restarting a running script.
    pub fn script_started(&self, script: &Instance) -> bool {
        self.state
            .borrow()
            .script_states
            .get(&script.referent())
            .is_some_and(|runtime| runtime.thread.is_some())
    }

    /// Queues a start job for one script added after [`Self::boot`] and
    /// drains the runnable work.
    ///
    /// A script created later in the session, for example a character
    /// `LocalScript` inserted by the engine, starts with its current enabled
    /// state. Calling this again for an already running script restarts it and
    /// is the caller's responsibility to avoid.
    pub fn start_script(&mut self, script: &Instance) {
        {
            let mut host = self.state.borrow_mut();
            if !host.booted {
                return;
            }
            let referent = script.referent();
            if !host.script_enabled(referent) {
                return;
            }
            let epoch = host
                .script_states
                .get(&referent)
                .map_or(0, |runtime| runtime.epoch);
            host.deferred.push_back(DeferredJob::StartScript {
                script: referent,
                epoch,
            });
        }
        let _ = drain_workpoint(&self.lua, &self.state);
    }

    /// Advances simulated time by `seconds` and runs one scheduler frame.
    ///
    /// Negative or non-finite deltas are treated as zero. The frame fires the
    /// `RunService` signals for the context kind and drains every resumption
    /// point in the canonical order.
    pub fn advance(&mut self, seconds: f64) {
        self.advance_profiled(seconds, None);
    }

    /// Advances simulated time by `seconds` and runs one scheduler frame,
    /// filling the optional phase timings.
    ///
    /// The clocks are only read when `phases` is `Some`, so an unprofiled
    /// frame pays nothing beyond one option check per signal and resumption
    /// point.
    pub fn advance_profiled(
        &mut self,
        seconds: f64,
        phases: Option<&mut crate::frame::ScriptFramePhases>,
    ) {
        let delta = if seconds.is_finite() && seconds > 0.0 {
            seconds
        } else {
            0.0
        };
        {
            let mut host = self.state.borrow_mut();
            host.time += delta;
        }
        let _ = frame::run_frame(&self.lua, &self.state, delta, phases);
    }

    /// Runs the network receive/dispatch phase without advancing clocks or
    /// simulation. The session uses it on the server after boot so
    /// `Players.PlayerAdded` handlers create per-player state before the
    /// join snapshot is built.
    pub fn receive_network(&mut self) -> Result<(), ScriptError> {
        crate::net::receive_phase(&self.lua, &self.state)
    }

    /// Creates an instance in the context's tree and flushes its events.
    pub fn new_instance(
        &mut self,
        class: &str,
        parent: Option<&Instance>,
    ) -> Result<Instance, ScriptError> {
        let dom = Rc::clone(&self.state.borrow().dom);
        let instance = dom.new_instance_with_parent(class, parent)?;
        flush(&self.lua, &self.state)?;
        Ok(instance)
    }

    /// The user settings store this context shares with its engine.
    pub fn user_settings_store(&self) -> Rc<RefCell<rbx_services::settings::SettingsStore>> {
        Rc::clone(&self.state.borrow().settings_store)
    }

    /// Replaces the user settings store and rebuilds the settings globals.
    ///
    /// The player calls this before boot with the store loaded from the data
    /// directory, so the first core-script line already sees the persisted
    /// values.
    pub fn set_user_settings_store(
        &mut self,
        store: Rc<RefCell<rbx_services::settings::SettingsStore>>,
    ) -> Result<(), ScriptError> {
        self.state.borrow_mut().settings_store = store;
        crate::settings::install_globals(&self.lua, &self.state)
    }

    /// Fires script-visible changes host code wrote to the settings store.
    pub fn flush_user_settings(&mut self) -> Result<(), ScriptError> {
        crate::settings::flush_changes(&self.lua, &self.state)
    }

    /// The place settings store this context exposes through `PlaceSettings`.
    pub fn place_settings_store(
        &self,
    ) -> Rc<RefCell<rbx_services::place_settings::PlaceSettingsStore>> {
        Rc::clone(&self.state.borrow().place_settings_store)
    }

    /// Replaces the place settings store.
    ///
    /// The player calls this before boot with the store loaded from the data
    /// directory for the current place, so the first accessor already reads
    /// the persisted values. The registered methods capture the host, not the
    /// store, so no reinstall is needed.
    pub fn set_place_settings_store(
        &mut self,
        store: Rc<RefCell<rbx_services::place_settings::PlaceSettingsStore>>,
    ) {
        self.state.borrow_mut().place_settings_store = store;
    }

    /// The Lua state, for in-crate tests and host helpers.
    #[cfg(test)]
    pub(crate) fn lua(&self) -> &Lua {
        &self.lua
    }

    /// Fetches a service from the `DataModel`, creating it when needed.
    pub fn get_service(&mut self, class: &str) -> Result<Option<Instance>, ScriptError> {
        let data_model = self.state.borrow().data_model.clone();
        let service = data_model.get_service(class)?;
        flush(&self.lua, &self.state)?;
        Ok(service)
    }

    /// Installs the badge store shared with this context's peers.
    pub fn set_badge_store(&mut self, store: Option<Rc<RefCell<crate::badge_api::BadgeStore>>>) {
        self.state.borrow_mut().badge_store = store;
    }

    /// Fires the `BadgeService.OnBadgeAwarded` events waiting in the store.
    ///
    /// The client engine calls this once per frame; the queue is shared with
    /// the server context, so a server `AwardBadge` reaches the client's
    /// notification UI without a network round trip.
    pub fn fire_badge_awards(&mut self) -> Result<(), ScriptError> {
        if self.state.borrow().badge_store.is_none() {
            return Ok(());
        }
        let Some(service) = self.get_service("BadgeService")? else {
            return Ok(());
        };
        let state = Rc::clone(&self.state);
        crate::badge_api::deliver_awards(&self.lua, &state, &service)
    }

    /// Writes a property from host code, applying the script lifecycle rules
    /// and flushing the resulting occurrences.
    pub fn set_property(
        &mut self,
        instance: &Instance,
        name: &str,
        value: Variant,
    ) -> Result<(), ScriptError> {
        let value = variant_to_lua(&self.lua, &self.state, &value)?;
        instance_api::write_property(&self.lua, &self.state, instance, name, value, false)
    }

    /// Sets `Parent` from host code and flushes the resulting occurrences.
    pub fn set_parent(
        &mut self,
        instance: &Instance,
        parent: Option<&Instance>,
    ) -> Result<(), ScriptError> {
        instance.set_parent(parent)?;
        flush(&self.lua, &self.state)
    }

    /// Destroys an instance from host code and flushes the resulting
    /// occurrences.
    pub fn destroy(&mut self, instance: &Instance) -> Result<(), ScriptError> {
        instance.destroy()?;
        flush(&self.lua, &self.state)
    }
}

/// The scripts that should receive an initial start job, in preorder, with the
/// epoch current when the job is queued.
fn initial_scripts(host: &HostState) -> Vec<(Ref, u64)> {
    host.data_model
        .descendants()
        .into_iter()
        .filter(|instance| is_script_class(host, instance))
        .filter(|instance| host.script_enabled(instance.referent()))
        .map(|instance| {
            let referent = instance.referent();
            let epoch = host
                .script_states
                .get(&referent)
                .map_or(0, |state| state.epoch);
            (referent, epoch)
        })
        .collect()
}

/// Whether the instance is a `BaseScript` or `ModuleScript`.
pub(crate) fn is_a(metadata: &dyn ScriptMetadata, class: &str, base: &str) -> bool {
    class == base || metadata.inherits(class, base)
}

pub(crate) fn is_script_class(host: &HostState, instance: &Instance) -> bool {
    let class = instance.class_name();
    is_a(host.metadata.as_ref(), class, "BaseScript")
        || is_a(host.metadata.as_ref(), class, "ModuleScript")
}

/// Whether `instance` may start in `host`'s context right now.
pub(crate) fn is_eligible(host: &HostState, instance: &Instance) -> bool {
    let class = instance.class_name();
    if is_a(host.metadata.as_ref(), class, "ModuleScript")
        || !is_a(host.metadata.as_ref(), class, "BaseScript")
    {
        return false;
    }
    if host.metadata.inherits(class, "LocalScript") || class == "LocalScript" {
        if host.kind != ScriptContextKind::Client {
            return false;
        }
        let mut current = instance.parent();
        while let Some(node) = current {
            let node_class = node.class_name();
            if is_a(host.metadata.as_ref(), node_class, "ReplicatedFirst") {
                return true;
            }
            if is_a(host.metadata.as_ref(), node_class, "CoreGui") || node_class == "CoreGui" {
                return true;
            }
            let node_name = node.name();
            if matches!(
                node_name.as_str(),
                "PlayerScripts" | "PlayerGui" | "Backpack" | "Character"
            ) {
                return true;
            }
            // A character model is named after its player (or a place
            // script may rename it), so the container check is structural:
            // any `Model` with a `Humanoid` is a character.
            if is_a(host.metadata.as_ref(), node_class, "Model")
                && node.find_first_child_of_class("Humanoid").is_some()
            {
                return true;
            }
            current = node.parent();
        }
        return false;
    }
    let mut current = instance.parent();
    let mut in_tree = false;
    let mut in_server_storage = false;
    let mut in_workspace = false;
    let mut in_server_script_service = false;
    let mut in_actor = false;
    while let Some(node) = current {
        let node_class = node.class_name();
        if node.referent() == host.data_model.referent() {
            in_tree = true;
        }
        if is_a(host.metadata.as_ref(), node_class, "ServerStorage") {
            in_server_storage = true;
        }
        if is_a(host.metadata.as_ref(), node_class, "Workspace") {
            in_workspace = true;
        }
        if is_a(host.metadata.as_ref(), node_class, "ServerScriptService") {
            in_server_script_service = true;
        }
        if is_a(host.metadata.as_ref(), node_class, "Actor") {
            in_actor = true;
        }
        current = node.parent();
    }
    if in_server_storage || !in_tree {
        return false;
    }
    match host.run_context(instance) {
        0 => host.kind == ScriptContextKind::Server && (in_workspace || in_server_script_service),
        1 => host.kind == ScriptContextKind::Server,
        2 => host.kind == ScriptContextKind::Client,
        3 => host.kind == ScriptContextKind::Plugin && in_actor,
        _ => false,
    }
}

/// Delivers the queued `HttpService:RequestInternal` callbacks.
pub(crate) fn drain_web_callbacks(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<(), ScriptError> {
    let _ = lua;
    // Only the callbacks queued before this phase run now. A callback that
    // starts another request waits for the next frame, like the native
    // engine's asynchronous request dispatch.
    let pending = {
        let mut state = host.borrow_mut();
        std::mem::take(&mut state.pending_web_callbacks)
    };
    for (success, response, callback) in pending {
        host.borrow_mut().callback_core = true;
        let result = callback.call::<()>((success, Value::Table(response)));
        host.borrow_mut().callback_core = false;
        if let Err(error) = result {
            let message = error.to_string();
            host.borrow_mut().errors.push(crate::ErrorRecord {
                message: message.clone(),
                trace: message,
                script: None,
            });
        }
    }
    Ok(())
}

/// Pops deferred jobs and runnable threads until both queues are empty.
pub(crate) fn drain_workpoint(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    loop {
        let job = {
            let mut state = host.borrow_mut();
            state.deferred.pop_front()
        };
        if let Some(job) = job {
            run_deferred_job(lua, host, job)?;
            continue;
        }
        let runnable = {
            let mut state = host.borrow_mut();
            state.runnable.pop_front()
        };
        if let Some(runnable) = runnable {
            if let Some(parallel) = runnable.parallel
                && let Some(thread) = host.borrow_mut().threads.get_mut(&runnable.thread)
            {
                thread.parallel = parallel;
            }
            resume_thread(lua, host, runnable.thread, MultiValue::new(), None)?;
            continue;
        }
        break;
    }
    Ok(())
}

fn run_deferred_job(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    job: DeferredJob,
) -> Result<(), ScriptError> {
    match job {
        DeferredJob::StartScript { script, epoch } => run_start_job(lua, host, script, epoch),
        DeferredJob::StartCoreScript { script } => {
            let instance = host.borrow().instance(script);
            if let Some(instance) = instance {
                crate::corescript::start_core_script(lua, host, &instance)?;
            }
            Ok(())
        }
        DeferredJob::RunThread { thread, args } => {
            resume_thread(lua, host, thread, MultiValue::from_vec(args), None)
        }
        DeferredJob::Call {
            connection: _,
            handler,
            args,
            depth,
            script,
            suppress_error_signal,
        } => {
            let mut start = Vec::with_capacity(args.len() + 1);
            start.push(Value::Function(handler));
            start.extend(args);
            let thread =
                create_function_thread(lua, host, start, depth, script, false, None, Vec::new())?;
            if suppress_error_signal
                && let Some(record) = host.borrow_mut().threads.get_mut(&thread)
            {
                record.suppress_error_signal = true;
            }
            resume_thread(lua, host, thread, MultiValue::new(), None)
        }
        DeferredJob::ResumeWaiter {
            connection: _,
            thread,
            args,
        } => resume_thread(lua, host, thread, MultiValue::from_vec(args), None),
    }
}

/// Creates a not-yet-started thread whose first resume runs `start` through
/// the error-capturing wrapper.
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_function_thread(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    mut start: Vec<Value>,
    depth: u32,
    script: Option<Ref>,
    main: bool,
    module: Option<Ref>,
    require_stack: Vec<Ref>,
) -> Result<u64, ScriptError> {
    let helper = {
        let state = host.borrow();
        state
            .functions
            .helper
            .clone()
            .ok_or_else(|| ScriptError::Lua("host functions are not installed".to_owned()))?
    };
    let thread = lua.create_thread(helper)?;
    let key = thread.to_pointer() as usize;
    let mut state = host.borrow_mut();
    let id = state.next_thread;
    state.next_thread += 1;
    let core = state.callback_core
        || script.is_some_and(|script| state.script_core.contains(&script))
        || state
            .active
            .last()
            .and_then(|active| state.threads.get(active))
            .is_some_and(|thread| thread.core);
    state.thread_keys.insert(key, id);
    state.threads.insert(
        id,
        HostThread {
            thread,
            script,
            depth,
            parallel: false,
            cancelled: false,
            finished: false,
            module,
            require_stack,
            main,
            core,
            wrapped: true,
            pending_start: Some(std::mem::take(&mut start)),
            suppress_error_signal: false,
            pending_error_origin: None,
            remote_response: None,
        },
    );
    Ok(id)
}

/// Registers a script-created thread so the scheduler can track it.
pub(crate) fn register_raw_thread(
    _lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    thread: Thread,
    depth: u32,
    script: Option<Ref>,
) -> u64 {
    let key = thread.to_pointer() as usize;
    let mut state = host.borrow_mut();
    if let Some(existing) = state.thread_keys.get(&key) {
        return *existing;
    }
    let id = state.next_thread;
    state.next_thread += 1;
    let core = state.callback_core
        || script.is_some_and(|script| state.script_core.contains(&script))
        || state
            .active
            .last()
            .and_then(|active| state.threads.get(active))
            .is_some_and(|thread| thread.core);
    state.thread_keys.insert(key, id);
    state.threads.insert(
        id,
        HostThread {
            thread,
            script,
            depth,
            parallel: false,
            cancelled: false,
            finished: false,
            module: None,
            require_stack: Vec::new(),
            main: false,
            core,
            wrapped: false,
            pending_start: None,
            suppress_error_signal: false,
            pending_error_origin: None,
            remote_response: None,
        },
    );
    id
}

/// The thread id for a Luau thread, if the scheduler knows it.
pub(crate) fn thread_id(host: &HostState, thread: &Thread) -> Option<u64> {
    host.thread_keys
        .get(&(thread.to_pointer() as usize))
        .copied()
}

/// Resumes a thread and interprets its outcome.
pub(crate) fn resume_thread(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    id: u64,
    args: MultiValue,
    error: Option<Value>,
) -> Result<(), ScriptError> {
    resume_thread_with_origin(lua, host, id, args, error, None)
}

/// Resumes a thread with an error that crossed a `require` boundary.
///
/// `origin` is the module whose execution produced the error. It is recorded
/// on the resumed thread so that an uncaught failure can be attributed to that
/// module rather than to the requirer.
pub(crate) fn resume_thread_with_origin(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    id: u64,
    args: MultiValue,
    error: Option<Value>,
    origin: Option<Ref>,
) -> Result<(), ScriptError> {
    let (thread, pending, wrapped, module, skip) = {
        let mut state = host.borrow_mut();
        let Some(record) = state.threads.get_mut(&id) else {
            return Ok(());
        };
        if record.finished || record.cancelled {
            return Ok(());
        }
        if error.is_some()
            && let Some(origin) = origin
        {
            record.pending_error_origin = Some(origin);
        }
        let pending = if error.is_none() {
            record.pending_start.take()
        } else {
            None
        };
        (
            record.thread.clone(),
            pending,
            record.wrapped,
            record.module,
            false,
        )
    };
    if skip {
        return Ok(());
    }
    let args = match pending {
        Some(mut values) => {
            values.extend(args);
            MultiValue::from_vec(values)
        }
        None => args,
    };
    host.borrow_mut().active.push(id);
    let result: mlua::Result<MultiValue> = match error {
        Some(error) => thread.resume_error(error),
        None => thread.resume(args),
    };
    host.borrow_mut().active.pop();
    match result {
        Ok(values) => {
            if let Some((kind, payload)) = parse_yield(&values) {
                handle_yield(lua, host, id, &kind, payload)
            } else if !wrapped {
                finish_thread(host, id)
            } else {
                interpret_wrapped_result(lua, host, id, values, module)
            }
        }
        Err(error) => {
            let script = host
                .borrow()
                .threads
                .get(&id)
                .and_then(|thread| thread.script);
            let trace = format!("stack traceback:\n\t[C]: in ?\n{error}");
            fail_thread(
                lua,
                host,
                id,
                script,
                Value::String(lua.create_string(error.to_string())?),
                trace,
            );
            Ok(())
        }
    }
}

fn interpret_wrapped_result(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    id: u64,
    values: MultiValue,
    module: Option<Ref>,
) -> Result<(), ScriptError> {
    let values: Vec<Value> = values.into_iter().collect();
    if values.is_empty() {
        // A thread resumed after its body already ended yields no values and
        // carries no error; treat it as a normal completion.
        return finish_thread(host, id);
    }
    let ok = matches!(values.first(), Some(Value::Boolean(true)));
    let response = host
        .borrow()
        .threads
        .get(&id)
        .and_then(|thread| thread.remote_response);
    if ok {
        if let Some(response) = response {
            let returns = values.iter().skip(1).cloned().collect::<Vec<_>>();
            let result =
                crate::net::values_to_remote(lua, host, returns).map_err(|error| error.to_string());
            crate::net::respond_to_remote(host, response.call, result);
        }
        if let Some(module) = module {
            let result = values.into_iter().skip(1).collect::<Vec<_>>();
            require::finish_module(lua, host, module, Ok(result), None)?;
        }
        finish_thread(host, id)
    } else {
        let error = values.get(1).cloned().unwrap_or(Value::Nil);
        let trace = match values.get(2) {
            Some(Value::String(trace)) => trace.to_str()?.to_string(),
            _ => String::from("stack traceback:\n\t[C]: in ?"),
        };
        let script = host
            .borrow()
            .threads
            .get(&id)
            .and_then(|thread| thread.script);
        fail_thread(lua, host, id, script, error, trace);
        Ok(())
    }
}

/// Threads with no wrapper: any return is a normal completion.
fn finish_thread(host: &Rc<RefCell<HostState>>, id: u64) -> Result<(), ScriptError> {
    let mut state = host.borrow_mut();
    let (main, script) = match state.threads.get_mut(&id) {
        Some(record) => {
            record.finished = true;
            record.pending_error_origin = None;
            (record.main, record.script)
        }
        None => return Ok(()),
    };
    if main
        && let Some(script) = script
        && let Some(runtime) = state.script_states.get_mut(&script)
        && runtime.thread == Some(id)
    {
        runtime.thread = None;
    }
    Ok(())
}

/// Reports a thread failure and marks it finished. Module threads fail their
/// waiters through [`require::finish_module`].
fn fail_thread(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    id: u64,
    script: Option<Ref>,
    error: Value,
    trace: String,
) {
    let (module, suppress, pending, response) =
        host.borrow()
            .threads
            .get(&id)
            .map_or((None, false, None, None), |thread| {
                (
                    thread.module,
                    thread.suppress_error_signal,
                    thread.pending_error_origin,
                    thread.remote_response,
                )
            });
    if let Some(response) = response {
        let text = error
            .to_string()
            .unwrap_or_else(|_| "the remote callback failed".to_owned());
        crate::net::respond_to_remote(host, response.call, Err(text));
    }
    let origin = pending.filter(|origin| module_failure_matches(host, *origin, &error));
    let _ = finish_thread(host, id);
    if let Some(module) = module {
        let _ = require::finish_module(
            lua,
            host,
            module,
            Err((error, trace)),
            origin.or(Some(module)),
        );
        return;
    }
    report_uncaught(lua, host, origin.or(script), error, trace, !suppress);
}

/// Whether an error crossing `require` still refers to the recorded origin.
///
/// The stored error of the failing module must equal the value that reached
/// the requirer. This keeps a caught module error from blaming that module for
/// a later, unrelated failure in the same uninterrupted execution.
fn module_failure_matches(host: &Rc<RefCell<HostState>>, origin: Ref, raised: &Value) -> bool {
    let state = host.borrow();
    match state.modules.get(&origin) {
        Some(ModulePhase::Failed {
            error: expected, ..
        }) => error_values_match(expected, raised),
        _ => false,
    }
}

/// Structural equality for the error values the host can compare safely.
fn error_values_match(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Nil, Value::Nil) => true,
        (Value::Boolean(left), Value::Boolean(right)) => left == right,
        (Value::Integer(left), Value::Integer(right)) => left == right,
        (Value::Number(left), Value::Number(right)) => left == right,
        (Value::String(left), Value::String(right)) => left.as_bytes() == right.as_bytes(),
        (Value::Table(left), Value::Table(right)) => left.to_pointer() == right.to_pointer(),
        (Value::Function(left), Value::Function(right)) => left.to_pointer() == right.to_pointer(),
        (Value::Thread(left), Value::Thread(right)) => left.to_pointer() == right.to_pointer(),
        (Value::UserData(left), Value::UserData(right)) => left.to_pointer() == right.to_pointer(),
        (Value::LightUserData(left), Value::LightUserData(right)) => left.0 == right.0,
        _ => false,
    }
}

/// Parses a scheduler yield request.
fn parse_yield(values: &MultiValue) -> Option<(String, Vec<Value>)> {
    let mut values = values.clone().into_iter();
    let marker = values.next()?;
    if marker != yield_marker() {
        return None;
    }
    let kind = match values.next()? {
        Value::String(kind) => kind.to_str().ok()?.to_string(),
        _ => return None,
    };
    Some((kind, values.collect()))
}

/// Parks a thread according to its yield request.
fn handle_yield(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    id: u64,
    kind: &str,
    payload: Vec<Value>,
) -> Result<(), ScriptError> {
    if host
        .borrow()
        .threads
        .get(&id)
        .is_none_or(|thread| thread.cancelled || thread.finished)
    {
        return Ok(());
    }
    if let Some(record) = host.borrow_mut().threads.get_mut(&id) {
        // Reaching a scheduling point means any error that arrived through
        // `require` was caught or unwound; it no longer identifies a later
        // failure of this thread.
        record.pending_error_origin = None;
    }
    match kind {
        "wait" | "legacy_wait" => {
            let duration = payload
                .first()
                .and_then(number_value)
                .unwrap_or(0.0)
                .max(0.0);
            let (now, seq) = {
                let mut state = host.borrow_mut();
                let now = state.time;
                let seq = state.next_seq();
                (now, seq)
            };
            let (due, timer_kind, legacy) = if kind == "legacy_wait" {
                (now + duration.max(0.029), TimerKind::LegacyWait, true)
            } else {
                (now + duration, TimerKind::TaskWait, false)
            };
            let timer = Timer {
                due,
                seq,
                thread: id,
                start: now,
                kind: timer_kind,
                args: Vec::new(),
            };
            let mut state = host.borrow_mut();
            if legacy {
                state.legacy_timers.push(timer);
            } else {
                state.timers.push(timer);
            }
            Ok(())
        }
        "phase" => {
            let parallel = match payload.first() {
                Some(Value::String(value)) => value.to_str().is_ok_and(|kind| kind == "desync"),
                _ => false,
            };
            let mut state = host.borrow_mut();
            if let Some(thread) = state.threads.get_mut(&id) {
                thread.parallel = parallel;
            }
            state.runnable.push_back(Runnable {
                thread: id,
                parallel: None,
            });
            Ok(())
        }
        "signal_wait" | "wait_for_child" | "require" | "content_wait" | "service_wait" => Ok(()),
        "remote_call" => {
            crate::net::handle_remote_yield(host, id, &payload);
            Ok(())
        }
        _ => {
            let script = host
                .borrow()
                .threads
                .get(&id)
                .and_then(|thread| thread.script);
            let message = lua.create_string("script yielded unexpectedly")?;
            fail_thread(
                lua,
                host,
                id,
                script,
                Value::String(message),
                String::from("stack traceback:\n\t[C]: in ?"),
            );
            Ok(())
        }
    }
}

fn number_value(value: &Value) -> Option<f64> {
    match value {
        Value::Integer(value) => Some(*value as f64),
        Value::Number(value) => Some(*value),
        _ => None,
    }
}

/// The Luau thread handle for a scheduler thread id.
pub(crate) fn thread_value(host: &Rc<RefCell<HostState>>, id: u64) -> Result<Thread, ScriptError> {
    host.borrow()
        .threads
        .get(&id)
        .map(|thread| thread.thread.clone())
        .ok_or(ScriptError::InvalidThreadState("unknown thread"))
}

/// Appends a deferred job at the back of the queue.
pub(crate) fn push_deferred(host: &Rc<RefCell<HostState>>, job: DeferredJob) {
    host.borrow_mut().deferred.push_back(job);
}

/// Runs every timer due at or before the current simulated time, in
/// `(due, sequence)` order. Legacy timers run first when `legacy_first`.
pub(crate) fn resume_due_timers(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    legacy_first: bool,
) -> Result<(), ScriptError> {
    resume_selected_timers(lua, host, true, true, legacy_first)
}

/// Runs only the due task-wait and task-delay timers.
pub(crate) fn resume_due_task_timers(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<(), ScriptError> {
    resume_selected_timers(lua, host, true, false, false)
}

/// Runs only the due legacy `wait`/`spawn`/`delay` timers.
pub(crate) fn resume_due_legacy_timers(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<(), ScriptError> {
    resume_selected_timers(lua, host, false, true, true)
}

fn resume_selected_timers(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    include_task: bool,
    include_legacy: bool,
    legacy_first: bool,
) -> Result<(), ScriptError> {
    let (legacy, task, now) = {
        let mut state = host.borrow_mut();
        let now = state.time;
        let legacy = if include_legacy {
            std::mem::take(&mut state.legacy_timers)
        } else {
            Vec::new()
        };
        let task = if include_task {
            std::mem::take(&mut state.timers)
        } else {
            Vec::new()
        };
        (legacy, task, now)
    };
    let (mut legacy_due, legacy_keep) = split_due(legacy, now);
    let (mut task_due, task_keep) = split_due(task, now);
    {
        let mut state = host.borrow_mut();
        state.legacy_timers.extend(legacy_keep);
        state.timers.extend(task_keep);
    }
    sort_due(&mut legacy_due);
    sort_due(&mut task_due);
    let (first, second) = if legacy_first {
        (legacy_due, task_due)
    } else {
        (task_due, legacy_due)
    };
    for timer in first.into_iter().chain(second) {
        run_timer(lua, host, timer)?;
        drain_workpoint(lua, host)?;
    }
    Ok(())
}

fn split_due(timers: Vec<Timer>, now: f64) -> (Vec<Timer>, Vec<Timer>) {
    let mut due = Vec::new();
    let mut keep = Vec::new();
    for timer in timers {
        if timer.due <= now {
            due.push(timer);
        } else {
            keep.push(timer);
        }
    }
    (due, keep)
}

fn sort_due(timers: &mut [Timer]) {
    timers.sort_by(|left, right| {
        left.due
            .partial_cmp(&right.due)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(left.seq.cmp(&right.seq))
    });
}

fn run_timer(lua: &Lua, host: &Rc<RefCell<HostState>>, timer: Timer) -> Result<(), ScriptError> {
    let now = host.borrow().time;
    let elapsed = (now - timer.start).max(0.0);
    if timer.kind == TimerKind::WaitForChildTimeout {
        host.borrow_mut()
            .child_waits
            .retain(|wait| wait.thread != timer.thread);
    }
    let args = match timer.kind {
        TimerKind::TaskWait => vec![Value::Number(timer_elapsed(elapsed))],
        TimerKind::TaskDelay => timer.args,
        TimerKind::LegacyWait => vec![Value::Number(elapsed), Value::Number(now)],
        TimerKind::LegacySpawn => vec![Value::Number(elapsed), Value::Number(now)],
        TimerKind::LegacyDelay => Vec::new(),
        TimerKind::WaitForChildTimeout => vec![Value::Nil],
    };
    resume_thread(lua, host, timer.thread, MultiValue::from_vec(args), None)
}

/// Finds a child or parks the calling thread until one appears.
///
/// A found child returns immediately, even when `timeout` is zero or
/// negative. A non-positive timeout with no child returns `TimedOut`. An
/// infinite timeout parks the thread without a timer. A NaN timeout raises.
pub(crate) fn wait_for_child(
    host: &Rc<RefCell<HostState>>,
    target: &Instance,
    name: &str,
    recursive: bool,
    timeout: Option<f64>,
) -> Result<ChildWaitOutcome, ScriptError> {
    let member = if recursive {
        "WaitForDescendant"
    } else {
        "WaitForChild"
    };
    if timeout.is_some_and(f64::is_nan) {
        return Err(ScriptError::InvalidArgument {
            member,
            position: 2,
            expected: "a number of seconds",
        });
    }
    if let Some(child) = target.find_first_child(name, recursive) {
        return Ok(ChildWaitOutcome::Found(child));
    }
    if timeout.is_some_and(|seconds| seconds <= 0.0) {
        return Ok(ChildWaitOutcome::TimedOut);
    }
    let (thread, now) = {
        let state = host.borrow();
        let thread = state
            .current_thread()
            .ok_or(ScriptError::InvalidThreadState(
                "the wait must be called from a script thread",
            ))?;
        (thread, state.time)
    };
    let mut state = host.borrow_mut();
    state.child_waits.retain(|wait| wait.thread != thread);
    state.child_waits.push(ChildWait {
        thread,
        target: target.referent(),
        name: name.to_owned(),
        recursive,
    });
    if let Some(seconds) = timeout.filter(|seconds| seconds.is_finite()) {
        let seq = state.next_seq();
        state.timers.push(Timer {
            due: now + seconds,
            seq,
            thread,
            start: now,
            kind: TimerKind::WaitForChildTimeout,
            args: Vec::new(),
        });
    }
    Ok(ChildWaitOutcome::Parked)
}

/// Wakes the `WaitForChild`/`WaitForDescendant` waiters a tree occurrence
/// satisfies.
///
/// A matching waiter is removed from the parked set, its timeout timer is
/// cancelled, and the resumption is queued for the next resumption point so a
/// script observes the completed tree operation rather than a half-applied
/// parenting call.
pub(crate) fn wake_child_waits(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    event: &rbx_dom::Event,
) -> Result<(), ScriptError> {
    use rbx_dom::{EventArgs, SignalKind, SignalTarget};
    let recursive = match event.signal().kind() {
        SignalKind::ChildAdded => false,
        SignalKind::DescendantAdded => true,
        _ => return Ok(()),
    };
    let SignalTarget::Instance {
        referent: target, ..
    } = event.signal().target()
    else {
        return Ok(());
    };
    let EventArgs::Instance(child) = event.args() else {
        return Ok(());
    };
    let Some(child_instance) = host.borrow().instance(*child) else {
        return Ok(());
    };
    let name = child_instance.name();
    let mut threads: Vec<u64> = {
        let state = host.borrow();
        state
            .child_waits
            .iter()
            .filter(|wait| {
                wait.recursive == recursive && wait.target == *target && wait.name == name
            })
            .map(|wait| wait.thread)
            .collect()
    };
    threads.dedup();
    for thread in threads {
        {
            let mut state = host.borrow_mut();
            state.child_waits.retain(|wait| wait.thread != thread);
            state.timers.retain(|timer| {
                !(timer.thread == thread && timer.kind == TimerKind::WaitForChildTimeout)
            });
        }
        let value = Value::UserData(instance_api::instance_value(lua, host, &child_instance)?);
        host.borrow_mut()
            .deferred
            .push_back(DeferredJob::RunThread {
                thread,
                args: vec![value],
            });
    }
    Ok(())
}

/// The recorded elapsed time for a `task.wait` resumption.
///
/// A zero-duration wait resumed in the same scheduler point as its call
/// observes a tiny positive elapsed time, matching the observable contract
/// that a `task.wait(0)` resumption reports lateness greater than zero.
fn timer_elapsed(elapsed: f64) -> f64 {
    if elapsed > 0.0 { elapsed } else { 1.0e-6 }
}

/// Runs a queued script start.
fn run_start_job(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    script: Ref,
    epoch: u64,
) -> Result<(), ScriptError> {
    let instance = match host.borrow().instance(script) {
        Some(instance) => instance,
        None => return Ok(()),
    };
    let (enabled, current_epoch) = {
        let mut state = host.borrow_mut();
        let runtime = state.script_runtime(script);
        (runtime.enabled, runtime.epoch)
    };
    if !enabled || epoch != current_epoch {
        return Ok(());
    }
    let eligible = {
        let state = host.borrow();
        is_eligible(&state, &instance)
    };
    if !eligible {
        return Ok(());
    }
    let source = host.borrow().source_of(&instance);
    let full_name = instance.get_full_name();
    let environment = globals::chunk_environment(lua, host, &instance)?;
    let function = match lua
        .load(&source)
        .set_name(&full_name)
        .set_environment(environment)
        .into_function()
    {
        Ok(function) => function,
        Err(error) => {
            report_compile_error(lua, host, script, error.to_string());
            return Ok(());
        }
    };
    let thread = create_function_thread(
        lua,
        host,
        vec![Value::Function(function)],
        0,
        Some(script),
        true,
        None,
        Vec::new(),
    )?;
    {
        let mut state = host.borrow_mut();
        if let Some(runtime) = state.script_states.get_mut(&script) {
            runtime.thread = Some(thread);
        }
    }
    resume_thread(lua, host, thread, MultiValue::new(), None)
}

/// Records and reports an uncaught thread error.
pub(crate) fn report_uncaught(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    script: Option<Ref>,
    error: Value,
    trace: String,
    fire_signal: bool,
) {
    let message = match &error {
        Value::String(text) => text.to_str().ok().map(|text| text.to_string()),
        other => other.to_string().ok(),
    }
    .unwrap_or_else(|| "unknown error".to_owned());
    let script_instance = script.and_then(|referent| host.borrow().instance(referent));
    let suppress = {
        let state = host.borrow();
        state.reporting_error
    };
    {
        let mut state = host.borrow_mut();
        state.errors.push(ErrorRecord {
            message: message.clone(),
            trace: trace.clone(),
            script: script_instance.clone(),
        });
    }
    if suppress || !fire_signal {
        return;
    }
    let Some(script_context) = host.borrow().script_context else {
        return;
    };
    let script_value = match script_instance {
        Some(instance) => match instance_api::instance_value(lua, host, &instance) {
            Ok(value) => Value::UserData(value),
            Err(_) => Value::Nil,
        },
        None => Value::Nil,
    };
    let args = match lua.create_string(&message) {
        Ok(message) => vec![
            Value::String(message),
            match lua.create_string(&trace) {
                Ok(trace) => Value::String(trace),
                Err(_) => Value::Nil,
            },
            script_value,
        ],
        Err(_) => return,
    };
    {
        let mut state = host.borrow_mut();
        state.reporting_error = true;
    }
    let _ = signal_api::fire_named(lua, host, script_context, "Error", args);
    host.borrow_mut().reporting_error = false;
}

/// Records and reports a compile error.
pub(crate) fn report_compile_error(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    script: Ref,
    message: String,
) {
    let instance = host.borrow().instance(script);
    let full_name = instance
        .as_ref()
        .map_or_else(String::new, Instance::get_full_name);
    let text = if message.starts_with(&full_name) {
        message
    } else {
        format!("{full_name}: {message}")
    };
    {
        let mut state = host.borrow_mut();
        state.errors.push(ErrorRecord {
            message: text.clone(),
            trace: String::from("stack traceback:\n\t[C]: in ?"),
            script: instance.clone(),
        });
    }
    let Some(script_context) = host.borrow().script_context else {
        return;
    };
    let script_value = match instance {
        Some(instance) => match instance_api::instance_value(lua, host, &instance) {
            Ok(value) => Value::UserData(value),
            Err(_) => Value::Nil,
        },
        None => Value::Nil,
    };
    let Ok(message) = lua.create_string(&text) else {
        return;
    };
    let Ok(trace) = lua.create_string("stack traceback:\n\t[C]: in ?") else {
        return;
    };
    {
        let mut state = host.borrow_mut();
        state.reporting_error = true;
    }
    let _ = signal_api::fire_named(
        lua,
        host,
        script_context,
        "Error",
        vec![Value::String(message), Value::String(trace), script_value],
    );
    host.borrow_mut().reporting_error = false;
}

/// Installs the DOM emission observer.
///
/// The observer runs occurrences inside the tree operation that produced
/// them, so immediate handlers observe mid-operation state. Deferred
/// occurrences are enqueued exactly as before. The queue is still filled; the
/// host discards it in [`flush`] because every event has already been seen.
fn install_emission_observer(state: &Rc<RefCell<HostState>>) {
    let weak = Rc::downgrade(state);
    let observer: EventObserver = Rc::new(move |event| {
        let Some(host) = weak.upgrade() else {
            return;
        };
        let lua = host.borrow().lua.clone();
        if let Some(lua) = lua {
            let _ = signal_api::dispatch_dom_event(&lua, &host, event);
        }
    });
    let dom = Rc::clone(&state.borrow().dom);
    dom.set_event_observer(Some(observer));
}

/// Flushes every pending DOM occurrence.
///
/// With the emission observer installed every occurrence was already
/// dispatched at its emission point, so the queue is drained without a second
/// delivery. The queue remains available to consumers that do not install an
/// observer.
pub(crate) fn flush(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let (dom, service) = {
        let state = host.borrow();
        (Rc::clone(&state.dom), state.network.clone())
    };
    if dom.event_observer().is_some() {
        // A replication server drains the queue at its send point so it can
        // observe the same occurrences. Leave them queued for it.
        if let Some(service) = service {
            // A flush can run from inside a network callback while the
            // service is mutably borrowed; never re-borrow it there.
            let consumes = service
                .try_borrow()
                .map(|service| service.consumes_dom_events())
                .unwrap_or(true);
            if consumes {
                return Ok(());
            }
        }
        dom.drain_events();
        return Ok(());
    }
    loop {
        let events = dom.drain_events();
        if events.is_empty() {
            return Ok(());
        }
        for event in events {
            signal_api::dispatch_dom_event(lua, host, &event)?;
        }
    }
}

/// Resets a suspended thread so it can never run, and makes it dead from
/// Luau's perspective.
pub(crate) fn kill_thread(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    id: u64,
) -> Result<(), ScriptError> {
    let (thread, was_active) = {
        let mut state = host.borrow_mut();
        let active = state.active.last().copied() == Some(id);
        let Some(record) = state.threads.get_mut(&id) else {
            return Ok(());
        };
        record.cancelled = true;
        (record.thread.clone(), active)
    };
    remove_thread_work(host, id);
    if was_active {
        return Ok(());
    }
    let empty = {
        let state = host.borrow();
        state
            .functions
            .empty
            .clone()
            .ok_or_else(|| ScriptError::Lua("host functions are not installed".to_owned()))?
    };
    let _ = thread.reset(empty);
    let _ = thread.resume::<MultiValue>(());
    if let Some(record) = host.borrow_mut().threads.get_mut(&id) {
        record.finished = true;
        record.cancelled = true;
    }
    let _ = lua;
    Ok(())
}

/// Drops timers, queued invocations and hidden `Wait` connections owned by a
/// thread.
pub(crate) fn remove_thread_work(host: &Rc<RefCell<HostState>>, id: u64) {
    let mut state = host.borrow_mut();
    state.timers.retain(|timer| timer.thread != id);
    state.legacy_timers.retain(|timer| timer.thread != id);
    state.child_waits.retain(|wait| wait.thread != id);
    state.runnable.retain(|runnable| runnable.thread != id);
    state.deferred.retain(|job| match job {
        DeferredJob::RunThread { thread, .. } => *thread != id,
        DeferredJob::ResumeWaiter { thread, .. } => *thread != id,
        _ => true,
    });
    let removed: Vec<(u64, HostSignal)> = state
        .connection_records
        .iter()
        .filter(|(_, record)| matches!(record.handler, ConnectionHandler::Waiter(waiter) if waiter == id))
        .map(|(connection, record)| (*connection, record.signal.clone()))
        .collect();
    for (connection, signal) in removed {
        if let Some(record) = state.connection_records.get_mut(&connection) {
            record.live = false;
        }
        if let Some(order) = state.connections.get_mut(&signal) {
            order.retain(|candidate| *candidate != connection);
        }
    }
    drop(state);
    crate::net::cancel_thread(host, id);
}

/// Cancels every script thread and queued start for a script.
pub(crate) fn cancel_script(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    script: Ref,
) -> Result<(), ScriptError> {
    let thread = {
        let mut state = host.borrow_mut();
        let Some(runtime) = state.script_states.get_mut(&script) else {
            return Ok(());
        };
        runtime.epoch += 1;
        runtime.thread.take()
    };
    if let Some(thread) = thread {
        kill_thread(lua, host, thread)?;
    }
    let mut state = host.borrow_mut();
    state.deferred.retain(|job| match job {
        DeferredJob::StartScript { script: queued, .. } => *queued != script,
        _ => true,
    });
    Ok(())
}

/// The depth at which a new nested unit would run, or an error at the limit.
pub(crate) fn next_depth(state: &HostState) -> Result<u32, ScriptError> {
    let depth = state.current_depth() + 1;
    if depth > MAX_REENTRANCY {
        Err(ScriptError::Reentrancy)
    } else {
        Ok(depth)
    }
}

/// Task-library helpers shared with other modules.
pub(crate) mod tasks {
    use super::*;

    pub(crate) fn spawn(
        lua: &Lua,
        host: &Rc<RefCell<HostState>>,
        target: Value,
        args: Vec<Value>,
    ) -> Result<Thread, ScriptError> {
        match target {
            Value::Function(function) => {
                let depth = {
                    let state = host.borrow();
                    state.current_depth()
                };
                let script = {
                    let state = host.borrow();
                    state
                        .active
                        .last()
                        .and_then(|id| state.threads.get(id))
                        .and_then(|thread| thread.script)
                };
                let id = create_function_thread(
                    lua,
                    host,
                    vec![Value::Function(function)],
                    depth,
                    script,
                    false,
                    None,
                    Vec::new(),
                )?;
                resume_thread(lua, host, id, MultiValue::from_vec(args), None)?;
                Ok(host
                    .borrow()
                    .threads
                    .get(&id)
                    .expect("thread record exists")
                    .thread
                    .clone())
            }
            Value::Thread(thread) => {
                let id = {
                    let state = host.borrow();
                    thread_id(&state, &thread)
                };
                let id = match id {
                    Some(id) => id,
                    None => {
                        let (depth, script) = {
                            let state = host.borrow();
                            (
                                state.current_depth(),
                                state
                                    .active
                                    .last()
                                    .and_then(|id| state.threads.get(id))
                                    .and_then(|thread| thread.script),
                            )
                        };
                        register_raw_thread(lua, host, thread.clone(), depth, script)
                    }
                };
                resume_thread(lua, host, id, MultiValue::from_vec(args), None)?;
                Ok(thread)
            }
            _ => Err(ScriptError::InvalidArgument {
                member: "spawn",
                position: 1,
                expected: "function or thread",
            }),
        }
    }

    pub(crate) fn schedule(
        lua: &Lua,
        host: &Rc<RefCell<HostState>>,
        target: Value,
        depth: u32,
        script: Option<Ref>,
    ) -> Result<u64, ScriptError> {
        match target {
            Value::Function(function) => create_function_thread(
                lua,
                host,
                vec![Value::Function(function)],
                depth,
                script,
                false,
                None,
                Vec::new(),
            ),
            Value::Thread(thread) => {
                let known = {
                    let state = host.borrow();
                    thread_id(&state, &thread)
                };
                Ok(match known {
                    Some(id) => id,
                    None => register_raw_thread(lua, host, thread, depth, script),
                })
            }
            _ => Err(ScriptError::InvalidArgument {
                member: "delay",
                position: 2,
                expected: "function or thread",
            }),
        }
    }
}
