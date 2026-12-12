//! Luau scripting host: VM integration and the engine API exposed to scripts.
//!
//! One [`ScriptContext`] owns one Luau VM, one instance-tree root, a module
//! cache, signal connections and a deterministic scheduler. The host never
//! reads a wall clock: callers advance simulated time with
//! [`ScriptContext::advance`], which runs one scheduler frame and every
//! resumption point in the order described by `docs/spec/frame-pipeline.md`.
//!
//! The host exposes only the primitives needed by the script host itself:
//! [`ScriptMetadata`] supplies class defaults and enum declarations, and the
//! caller supplies the instance tree. The Luau-facing environment follows
//! `docs/spec/script-host.md`.

mod analytics_api;
mod anim;
mod anim_api;
mod api;
mod asset_service_api;
mod audio;
mod avatar_editor_api;
mod badge_api;
mod camera_api;
mod character;
mod character_api;
mod client_settings;
mod constraint_api;
mod content;
mod content_api;
mod content_state;
mod convert;
mod coregui_api;
mod coregui_script;
mod corescript;
mod corescript_api;
mod curve_api;
mod datatypes;
mod editable;
mod effects;
mod engine_service_api;
mod enum_api;
mod error;
mod flags;
mod frame;
mod generation_api;
mod globals;
mod gui_api;
mod host;
mod humanoid_api;
mod input;
mod instance_api;
mod media_api;
mod metadata;
mod mouse;
mod net;
mod part_api;
mod pathfinding_api;
mod place_settings_api;
mod player_api;
mod require;
mod selector;
mod services;
mod services_api;
mod settings;
mod signal_api;
mod social_api;
mod spatial_api;
mod style_api;
mod task;
mod terrain;
mod terrain_api;
mod test_service_api;
mod text;
mod textchat;
mod tool_api;
mod web_api;
mod world;
mod world_api;

pub use anim::{
    AnimError, AnimProvider, AnimWrite, AnimationAdvance, AnimationEvent, PlaybackState,
    TrackHandle, TrackInfo, TweenAdvance, TweenEvent, TweenHandle, TweenInfoSpec,
};
pub use api::{
    font_alias_property, font_size_pixels, font_size_value, normalize_loaded_font_aliases,
    transform_property,
};
pub use audio::{
    AudioArgument, AudioEnumValue, AudioEvent, AudioResultValue, AudioService, AudioServiceError,
    AudioValue, PlayerEvent, SoundAsset, SoundAssetResolver, SoundEvent, WiringEvent,
};
pub use badge_api::BadgeStore;
pub use camera_api::{
    CameraProjection, CameraViewport, MAX_FIELD_OF_VIEW, MIN_FIELD_OF_VIEW, ProjectedCameraPoint,
};
pub use character::{
    AvatarInfoValue, CharacterError, CharacterService, DescriptionFields, PropertyOutcome,
    PropertyWrite,
};
pub use client_settings::{
    CLIENT_SETTINGS_BASE, ClientSettings, DEFAULT_SETTINGS_TTL_SECS, MAX_SETTINGS_BYTES,
    PC_DESKTOP_CLIENT, SettingEntry, SettingsError, SettingsOptions, SettingsResponse,
    SettingsTransport, application_url, cache_path, find_local_settings, load_local_settings,
    parse_local_settings, parse_settings_map, parse_settings_payload, unix_now_secs,
};
pub use content::{ContentEvent, ContentKind, ContentService, ContentStatus};
pub use coregui_api::{CoreGuiService, CoreGuiType, CoreNotification};
pub use corescript::CoreScriptSource;
pub use effects::{EffectApiError, EffectService};
pub use error::{ErrorRecord, OutputKind, OutputRecord, ScriptError};
pub use flags::{FlagSource, FlagValue};
pub use frame::ScriptFramePhases;
pub use gui_api::{
    GuiInputEvent, GuiInteraction, GuiMouseEvent, GuiSignal, GuiSignalSink, LayoutNodeTree,
    PageChange, PageLayoutState, PageRequest,
};
pub use host::{LuaUrlRegistration, ScriptContext, ScriptContextKind};
pub use input::{
    ActionCallView, ActionInputView, BoundActionInfoView, CORE_ACTION_PRIORITY, InputActionHandler,
    InputEventSink, InputEventView, InputObjectView, InputProperty, InputProvider,
    InputProviderError, PLACE_ACTION_PRIORITY_LIMIT,
};
pub use metadata::{MemberSecurity, PropertySpec, ScriptMetadata};
pub use mlua;
pub use net::{
    ChatMessageData, MAX_REMOTE_TABLE_DEPTH, NetworkError, NetworkEvent, NetworkService,
    RemoteArgs, RemoteCall, RemoteGraph, RemoteTable, RemoteTableId, RemoteValue,
};
pub use services::{
    DataStoreProvider, DataStoreTransform, HashTransform, HttpProvider, HttpResponseView, KeyInfo,
    MarketplaceProvider, MemoryHashMapUpdate, MemoryQueueRead, MemoryRangeBound, MemorySortKey,
    MemorySortedEntry, MemorySortedUpdate, MemoryStoreProvider, MemoryUpdateDecision,
    MessageDelivery, MessagingProvider, PromptEventKind, ServiceCallResult, ServiceCharge,
    ServiceError, ServiceEvent, ServiceKey, ServicePages, ServiceRuntime, ServiceTable,
    ServiceTicket, ServiceUnsupported, ServiceUpdateDecision, ServiceUpdateOutcome, ServiceValue,
    SortedTransform, TeleportAsyncOutcome, TeleportProvider,
};
pub use style_api::{
    StyledValueProvider, decode_rule_properties, encode_rule_properties, rule_properties,
};
pub use terrain::{
    TerrainApiError, TerrainChannel, TerrainChannelRead, TerrainChannelWrite, TerrainProvider,
    TerrainRegionCell, TerrainRegionSnapshot, TerrainVoxels,
};
pub use text::{MeasuredText, TextBoundsProvider, TextMeasure};
pub use web_api::{WebApi, WebRequest, WebResponse};
pub use world::{
    AssemblyVelocity, CollisionSummary, ConstraintBody, EventArg, IkChain, IkGoal, IkKind, IkPose,
    NetworkOwnershipCheck, OverlapQuery, PhysicsStep, PhysicsStepOutput, PhysicsWrite, QueryFilter,
    RaycastQuery, SignalEmission, SignalTarget, TouchKind, TouchTransition, WorldQueries,
    WorldQueryError, WorldRaycastResult,
};
