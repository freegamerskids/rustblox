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

mod anim;
mod anim_api;
mod api;
mod audio;
mod camera_api;
mod character;
mod character_api;
mod content;
mod convert;
mod coregui_api;
mod coregui_script;
mod corescript;
mod corescript_api;
mod datatypes;
mod effects;
mod enum_api;
mod error;
mod flags;
mod frame;
mod globals;
mod gui_api;
mod host;
mod input;
mod instance_api;
mod metadata;
mod net;
mod require;
mod services;
mod services_api;
mod signal_api;
mod spatial_api;
mod style_api;
mod task;
mod terrain;
mod terrain_api;
mod world;
mod world_api;

pub use anim::{
    AnimError, AnimProvider, AnimWrite, AnimationAdvance, AnimationEvent, PlaybackState,
    TrackHandle, TrackInfo, TweenAdvance, TweenEvent, TweenHandle, TweenInfoSpec,
};
pub use api::transform_property;
pub use audio::{
    AudioArgument, AudioEnumValue, AudioEvent, AudioResultValue, AudioService, AudioServiceError,
    AudioValue, PlayerEvent, SoundAsset, SoundAssetResolver, SoundEvent, WiringEvent,
};
pub use camera_api::{
    CameraProjection, CameraViewport, MAX_FIELD_OF_VIEW, MIN_FIELD_OF_VIEW, ProjectedCameraPoint,
};
pub use character::{CharacterError, CharacterService, PropertyOutcome, PropertyWrite};
pub use content::{ContentEvent, ContentKind, ContentService, ContentStatus};
pub use coregui_api::{CoreGuiService, CoreGuiType, CoreNotification};
pub use corescript::CoreScriptSource;
pub use effects::{EffectApiError, EffectService};
pub use error::{ErrorRecord, OutputKind, OutputRecord, ScriptError};
pub use flags::FlagValue;
pub use gui_api::{GuiInputEvent, GuiInteraction, GuiMouseEvent, GuiSignal, GuiSignalSink};
pub use host::{ScriptContext, ScriptContextKind};
pub use input::{
    ActionCallView, ActionInputView, BoundActionInfoView, CORE_ACTION_PRIORITY, InputActionHandler,
    InputEventSink, InputEventView, InputObjectView, InputProperty, InputProvider,
    InputProviderError, PLACE_ACTION_PRIORITY_LIMIT,
};
pub use metadata::{MemberSecurity, PropertySpec, ScriptMetadata};
pub use net::{
    MAX_REMOTE_TABLE_DEPTH, NetworkError, NetworkEvent, NetworkService, RemoteArgs, RemoteCall,
    RemoteGraph, RemoteTable, RemoteTableId, RemoteValue,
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
pub use style_api::{decode_rule_properties, encode_rule_properties, rule_properties};
pub use terrain::{
    TerrainApiError, TerrainChannel, TerrainChannelRead, TerrainChannelWrite, TerrainProvider,
    TerrainRegionCell, TerrainRegionSnapshot, TerrainVoxels,
};
pub use world::{
    AssemblyVelocity, EventArg, NetworkOwnershipCheck, OverlapQuery, PhysicsStep,
    PhysicsStepOutput, PhysicsWrite, QueryFilter, RaycastQuery, SignalEmission, SignalTarget,
    TouchKind, TouchTransition, WorldQueries, WorldQueryError, WorldRaycastResult,
};
