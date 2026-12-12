//! The `PlaceSettings` service: typed per-place settings over a persisted store.
//!
//! The pinned reflection dump declares one getter/setter pair per avatar
//! setting (`GetAvatarType`/`SetAvatarType`, `GetCustomHeadId`/`SetCustomHeadId`,
//! the scale ranges and so on) plus the rollout members. The public class
//! reference (`https://create.roblox.com/docs/reference/engine/classes/PlaceSettings`)
//! documents the rollout members; the avatar accessors are the typed avatar
//! settings the Studio Avatar Settings window edits
//! (`https://create.roblox.com/docs/studio/avatar-settings` documents their
//! meanings and defaults: every mode defaults to `PlayerChoice`, every custom
//! map is disabled and every custom asset id is `0`).
//!
//! Values live in [`rbx_services::place_settings::PlaceSettingsStore`], which
//! persists one JSON document per data directory with a section per place.
//! Every accessor reads and writes its own typed entry; no getter fabricates a
//! value the store does not hold and no setter accepts the wrong kind.
//!
//! Rollouts: `GetActiveRollouts` reports the rollout settings this engine has
//! active. The engine ships none, so the array is empty and both
//! `GetRolloutState`/`SetRolloutState` raise the documented "not an active
//! rollout setting" error for every name. `PublishToExperience` needs the
//! avatar-settings publish service, which a live client does not host; it
//! raises the engine's feature-gate error instead of pretending to publish.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Lua, Value};

use rbx_services::place_settings::PlaceSettingValue;

use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::InstanceData;

/// The value kind one accessor pair reads and writes.
#[derive(Clone, Copy)]
enum Kind {
    /// A boolean.
    Bool,
    /// A signed 64-bit integer.
    Int,
    /// An enum item of the named enumeration.
    Enum(&'static str),
    /// A `NumberRange`.
    NumberRange,
}

/// One getter/setter pair.
struct Accessor {
    get: &'static str,
    set: &'static str,
    key: &'static str,
    kind: Kind,
    default: DefaultValue,
}

impl Accessor {
    /// The value the accessor reads before the place has stored one.
    fn default(&self) -> PlaceSettingValue {
        match &self.default {
            DefaultValue::Bool(value) => PlaceSettingValue::Bool(*value),
            DefaultValue::Int(value) => PlaceSettingValue::Int(*value),
            DefaultValue::Enum(value) => {
                let Kind::Enum(name) = self.kind else {
                    return PlaceSettingValue::Int(0);
                };
                PlaceSettingValue::enumeration(name, *value)
            }
            DefaultValue::Range(min, max) => PlaceSettingValue::NumberRange {
                min: *min,
                max: *max,
            },
        }
    }
}

/// A default value literal.
enum DefaultValue {
    Bool(bool),
    Int(i64),
    Enum(u32),
    Range(f32, f32),
}

/// Every reflected avatar-setting accessor pair.
///
/// The table is generated from the pinned `Full-API-Dump.json`: each entry is
/// the getter, its setter, the store key and the typed kind both sides use.
const ACCESSORS: &[Accessor] = &[
    Accessor {
        get: "GetAnimationClipsMode",
        set: "SetAnimationClipsMode",
        key: "AnimationClipsMode",
        kind: Kind::Enum("AvatarSettingsAnimationClipsMode"),
        default: DefaultValue::Enum(0),
    },
    Accessor {
        get: "GetAppearanceMode",
        set: "SetAppearanceMode",
        key: "AppearanceMode",
        kind: Kind::Enum("AvatarSettingsAppearanceMode"),
        default: DefaultValue::Enum(0),
    },
    Accessor {
        get: "GetAvatarType",
        set: "SetAvatarType",
        key: "AvatarType",
        kind: Kind::Enum("GameAvatarType"),
        default: DefaultValue::Enum(2),
    },
    Accessor {
        get: "GetCustomAccessoryMode",
        set: "SetCustomAccessoryMode",
        key: "CustomAccessoryMode",
        kind: Kind::Enum("AvatarSettingsCustomAccessoryMode"),
        default: DefaultValue::Enum(0),
    },
    Accessor {
        get: "GetCustomBackAccessoryEnabled",
        set: "SetCustomBackAccessoryEnabled",
        key: "CustomBackAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomBackAccessoryId",
        set: "SetCustomBackAccessoryId",
        key: "CustomBackAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomBodyTypeScale",
        set: "SetCustomBodyTypeScale",
        key: "CustomBodyTypeScale",
        kind: Kind::NumberRange,
        default: DefaultValue::Range(0.0, 1.0),
    },
    Accessor {
        get: "GetCustomClassicPantsAccessoryEnabled",
        set: "SetCustomClassicPantsAccessoryEnabled",
        key: "CustomClassicPantsAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomClassicPantsAccessoryId",
        set: "SetCustomClassicPantsAccessoryId",
        key: "CustomClassicPantsAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomClassicShirtsAccessoryEnabled",
        set: "SetCustomClassicShirtsAccessoryEnabled",
        key: "CustomClassicShirtsAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomClassicShirtsAccessoryId",
        set: "SetCustomClassicShirtsAccessoryId",
        key: "CustomClassicShirtsAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomClassicTShirtsAccessoryEnabled",
        set: "SetCustomClassicTShirtsAccessoryEnabled",
        key: "CustomClassicTShirtsAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomClassicTShirtsAccessoryId",
        set: "SetCustomClassicTShirtsAccessoryId",
        key: "CustomClassicTShirtsAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomClimbAnimationEnabled",
        set: "SetCustomClimbAnimationEnabled",
        key: "CustomClimbAnimationEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomClimbAnimationId",
        set: "SetCustomClimbAnimationId",
        key: "CustomClimbAnimationId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomClothingMode",
        set: "SetCustomClothingMode",
        key: "CustomClothingMode",
        kind: Kind::Enum("AvatarSettingsCustomClothingMode"),
        default: DefaultValue::Enum(0),
    },
    Accessor {
        get: "GetCustomDressSkirtAccessoryEnabled",
        set: "SetCustomDressSkirtAccessoryEnabled",
        key: "CustomDressSkirtAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomDressSkirtAccessoryId",
        set: "SetCustomDressSkirtAccessoryId",
        key: "CustomDressSkirtAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomEyebrowEnabled",
        set: "SetCustomEyebrowEnabled",
        key: "CustomEyebrowEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomEyebrowId",
        set: "SetCustomEyebrowId",
        key: "CustomEyebrowId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomEyelashEnabled",
        set: "SetCustomEyelashEnabled",
        key: "CustomEyelashEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomEyelashId",
        set: "SetCustomEyelashId",
        key: "CustomEyelashId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomFaceAccessoryEnabled",
        set: "SetCustomFaceAccessoryEnabled",
        key: "CustomFaceAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomFaceAccessoryId",
        set: "SetCustomFaceAccessoryId",
        key: "CustomFaceAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomFaceEnabled",
        set: "SetCustomFaceEnabled",
        key: "CustomFaceEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomFaceId",
        set: "SetCustomFaceId",
        key: "CustomFaceId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomFallAnimationEnabled",
        set: "SetCustomFallAnimationEnabled",
        key: "CustomFallAnimationEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomFallAnimationId",
        set: "SetCustomFallAnimationId",
        key: "CustomFallAnimationId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomFrontAccessoryEnabled",
        set: "SetCustomFrontAccessoryEnabled",
        key: "CustomFrontAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomFrontAccessoryId",
        set: "SetCustomFrontAccessoryId",
        key: "CustomFrontAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomHairAccessoryEnabled",
        set: "SetCustomHairAccessoryEnabled",
        key: "CustomHairAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomHairAccessoryId",
        set: "SetCustomHairAccessoryId",
        key: "CustomHairAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomHeadAccessoryEnabled",
        set: "SetCustomHeadAccessoryEnabled",
        key: "CustomHeadAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomHeadAccessoryId",
        set: "SetCustomHeadAccessoryId",
        key: "CustomHeadAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomHeadEnabled",
        set: "SetCustomHeadEnabled",
        key: "CustomHeadEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomHeadId",
        set: "SetCustomHeadId",
        key: "CustomHeadId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomHeadScale",
        set: "SetCustomHeadScale",
        key: "CustomHeadScale",
        kind: Kind::NumberRange,
        default: DefaultValue::Range(0.0, 1.0),
    },
    Accessor {
        get: "GetCustomHeight",
        set: "SetCustomHeight",
        key: "CustomHeight",
        kind: Kind::NumberRange,
        default: DefaultValue::Range(0.0, 1.0),
    },
    Accessor {
        get: "GetCustomHeightScale",
        set: "SetCustomHeightScale",
        key: "CustomHeightScale",
        kind: Kind::NumberRange,
        default: DefaultValue::Range(0.0, 1.0),
    },
    Accessor {
        get: "GetCustomIdleAlt1AnimationEnabled",
        set: "SetCustomIdleAlt1AnimationEnabled",
        key: "CustomIdleAlt1AnimationEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomIdleAlt1AnimationId",
        set: "SetCustomIdleAlt1AnimationId",
        key: "CustomIdleAlt1AnimationId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomIdleAnimationEnabled",
        set: "SetCustomIdleAnimationEnabled",
        key: "CustomIdleAnimationEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomIdleAnimationId",
        set: "SetCustomIdleAnimationId",
        key: "CustomIdleAnimationId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomJacketAccessoryEnabled",
        set: "SetCustomJacketAccessoryEnabled",
        key: "CustomJacketAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomJacketAccessoryId",
        set: "SetCustomJacketAccessoryId",
        key: "CustomJacketAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomJumpAnimationEnabled",
        set: "SetCustomJumpAnimationEnabled",
        key: "CustomJumpAnimationEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomJumpAnimationId",
        set: "SetCustomJumpAnimationId",
        key: "CustomJumpAnimationId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomLeftArmEnabled",
        set: "SetCustomLeftArmEnabled",
        key: "CustomLeftArmEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomLeftArmId",
        set: "SetCustomLeftArmId",
        key: "CustomLeftArmId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomLeftLegEnabled",
        set: "SetCustomLeftLegEnabled",
        key: "CustomLeftLegEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomLeftLegId",
        set: "SetCustomLeftLegId",
        key: "CustomLeftLegId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomLeftShoesAccessoryEnabled",
        set: "SetCustomLeftShoesAccessoryEnabled",
        key: "CustomLeftShoesAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomLeftShoesAccessoryId",
        set: "SetCustomLeftShoesAccessoryId",
        key: "CustomLeftShoesAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomMoodEnabled",
        set: "SetCustomMoodEnabled",
        key: "CustomMoodEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomMoodId",
        set: "SetCustomMoodId",
        key: "CustomMoodId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomNeckAccessoryEnabled",
        set: "SetCustomNeckAccessoryEnabled",
        key: "CustomNeckAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomNeckAccessoryId",
        set: "SetCustomNeckAccessoryId",
        key: "CustomNeckAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomPantsAccessoryEnabled",
        set: "SetCustomPantsAccessoryEnabled",
        key: "CustomPantsAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomPantsAccessoryId",
        set: "SetCustomPantsAccessoryId",
        key: "CustomPantsAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomProportionsScale",
        set: "SetCustomProportionsScale",
        key: "CustomProportionsScale",
        kind: Kind::NumberRange,
        default: DefaultValue::Range(0.0, 1.0),
    },
    Accessor {
        get: "GetCustomRightArmEnabled",
        set: "SetCustomRightArmEnabled",
        key: "CustomRightArmEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomRightArmId",
        set: "SetCustomRightArmId",
        key: "CustomRightArmId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomRightLegEnabled",
        set: "SetCustomRightLegEnabled",
        key: "CustomRightLegEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomRightLegId",
        set: "SetCustomRightLegId",
        key: "CustomRightLegId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomRightShoesAccessoryEnabled",
        set: "SetCustomRightShoesAccessoryEnabled",
        key: "CustomRightShoesAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomRightShoesAccessoryId",
        set: "SetCustomRightShoesAccessoryId",
        key: "CustomRightShoesAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomRunAnimationEnabled",
        set: "SetCustomRunAnimationEnabled",
        key: "CustomRunAnimationEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomRunAnimationId",
        set: "SetCustomRunAnimationId",
        key: "CustomRunAnimationId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomShirtAccessoryEnabled",
        set: "SetCustomShirtAccessoryEnabled",
        key: "CustomShirtAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomShirtAccessoryId",
        set: "SetCustomShirtAccessoryId",
        key: "CustomShirtAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomShortsAccessoryEnabled",
        set: "SetCustomShortsAccessoryEnabled",
        key: "CustomShortsAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomShortsAccessoryId",
        set: "SetCustomShortsAccessoryId",
        key: "CustomShortsAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomShoulderAccessoryEnabled",
        set: "SetCustomShoulderAccessoryEnabled",
        key: "CustomShoulderAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomShoulderAccessoryId",
        set: "SetCustomShoulderAccessoryId",
        key: "CustomShoulderAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomSweaterAccessoryEnabled",
        set: "SetCustomSweaterAccessoryEnabled",
        key: "CustomSweaterAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomSweaterAccessoryId",
        set: "SetCustomSweaterAccessoryId",
        key: "CustomSweaterAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomSwimAnimationEnabled",
        set: "SetCustomSwimAnimationEnabled",
        key: "CustomSwimAnimationEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomSwimAnimationId",
        set: "SetCustomSwimAnimationId",
        key: "CustomSwimAnimationId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomSwimIdleAnimationEnabled",
        set: "SetCustomSwimIdleAnimationEnabled",
        key: "CustomSwimIdleAnimationEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomSwimIdleAnimationId",
        set: "SetCustomSwimIdleAnimationId",
        key: "CustomSwimIdleAnimationId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomTShirtAccessoryEnabled",
        set: "SetCustomTShirtAccessoryEnabled",
        key: "CustomTShirtAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomTShirtAccessoryId",
        set: "SetCustomTShirtAccessoryId",
        key: "CustomTShirtAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomTorsoEnabled",
        set: "SetCustomTorsoEnabled",
        key: "CustomTorsoEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomTorsoId",
        set: "SetCustomTorsoId",
        key: "CustomTorsoId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomWaistAccessoryEnabled",
        set: "SetCustomWaistAccessoryEnabled",
        key: "CustomWaistAccessoryEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomWaistAccessoryId",
        set: "SetCustomWaistAccessoryId",
        key: "CustomWaistAccessoryId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomWalkAnimationEnabled",
        set: "SetCustomWalkAnimationEnabled",
        key: "CustomWalkAnimationEnabled",
        kind: Kind::Bool,
        default: DefaultValue::Bool(false),
    },
    Accessor {
        get: "GetCustomWalkAnimationId",
        set: "SetCustomWalkAnimationId",
        key: "CustomWalkAnimationId",
        kind: Kind::Int,
        default: DefaultValue::Int(0),
    },
    Accessor {
        get: "GetCustomWidthScale",
        set: "SetCustomWidthScale",
        key: "CustomWidthScale",
        kind: Kind::NumberRange,
        default: DefaultValue::Range(0.0, 1.0),
    },
    Accessor {
        get: "GetHitAndTouchDetectionMode",
        set: "SetHitAndTouchDetectionMode",
        key: "HitAndTouchDetectionMode",
        kind: Kind::Enum("AvatarSettingsHitAndTouchDetectionMode"),
        default: DefaultValue::Enum(0),
    },
];

/// Installs the `PlaceSettings` member functions into the context.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods = Vec::with_capacity(ACCESSORS.len() * 2 + 4);
    for accessor in ACCESSORS {
        methods.push((accessor.get, getter(lua, host, accessor)?));
        methods.push((accessor.set, setter(lua, host, accessor)?));
    }
    let active = lua.create_function(|lua, (this,): (AnyUserData,)| {
        place_settings_service(&this, "GetActiveRollouts")?;
        lua.create_table()
    })?;
    let get_rollout = lua.create_function(|_, (this, name): (AnyUserData, String)| {
        place_settings_service(&this, "GetRolloutState")?;
        Err::<Value, _>(mlua::Error::RuntimeError(format!(
            "PlaceSettings:GetRolloutState: '{name}' is not an active rollout setting"
        )))
    })?;
    let set_rollout =
        lua.create_function(|_, (this, name, _state): (AnyUserData, String, Value)| {
            place_settings_service(&this, "SetRolloutState")?;
            Err::<(), _>(mlua::Error::RuntimeError(format!(
                "PlaceSettings:SetRolloutState: '{name}' is not an active rollout setting"
            )))
        })?;
    let publish = lua.create_function(|_, this: AnyUserData| {
        place_settings_service(&this, "PublishToExperience")?;
        Err::<(), _>(mlua::Error::RuntimeError(
            "PlaceSettings:PublishToExperience is not yet enabled".to_owned(),
        ))
    })?;
    methods.push(("GetActiveRollouts", active));
    methods.push(("GetRolloutState", get_rollout));
    methods.push(("SetRolloutState", set_rollout));
    methods.push(("PublishToExperience", publish));
    let mut state = host.borrow_mut();
    for (name, function) in methods {
        state
            .functions
            .service_methods
            .insert(("PlaceSettings".to_owned(), name.to_owned()), function);
    }
    Ok(())
}

/// A getter for one accessor.
fn getter(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    accessor: &'static Accessor,
) -> Result<mlua::Function, ScriptError> {
    let host = Rc::clone(host);
    let key = accessor.key;
    let kind = accessor.kind;
    let default = accessor.default();
    let name = accessor.get;
    Ok(lua.create_function(move |lua, this: AnyUserData| {
        place_settings_service(&this, name)?;
        let store = Rc::clone(&host.borrow().place_settings_store);
        let value = store
            .borrow()
            .get(key)
            .cloned()
            .unwrap_or_else(|| default.clone());
        setting_to_lua(lua, &host, kind, &value).map_err(|message| {
            mlua::Error::RuntimeError(format!("PlaceSettings:{name}: {message}"))
        })
    })?)
}

/// A setter for one accessor.
fn setter(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    accessor: &'static Accessor,
) -> Result<mlua::Function, ScriptError> {
    let host = Rc::clone(host);
    let key = accessor.key;
    let kind = accessor.kind;
    let name = accessor.set;
    Ok(
        lua.create_function(move |lua, (this, value): (AnyUserData, Value)| {
            place_settings_service(&this, name)?;
            let value = lua_to_setting(lua, &host, kind, &value).map_err(|message| {
                mlua::Error::RuntimeError(format!("invalid argument #1 to '{name}' ({message})"))
            })?;
            let store = Rc::clone(&host.borrow().place_settings_store);
            store.borrow_mut().set(key, value);
            let error = store.borrow().last_error().map(str::to_owned);
            if let Some(error) = error {
                return Err(mlua::Error::RuntimeError(format!(
                    "PlaceSettings:{name}: cannot persist setting: {error}"
                )));
            }
            Ok(())
        })?,
    )
}

/// Requires a `PlaceSettings` receiver.
fn place_settings_service(this: &AnyUserData, member: &str) -> mlua::Result<()> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects a PlaceSettings")))?;
    if data.instance.class_name() != "PlaceSettings" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a PlaceSettings method"
        )));
    }
    Ok(())
}

/// Converts one stored setting to its Lua value.
fn setting_to_lua(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    kind: Kind,
    value: &PlaceSettingValue,
) -> Result<Value, String> {
    match kind {
        Kind::Bool => value
            .as_bool()
            .map(Value::Boolean)
            .ok_or_else(|| "the stored value is not a boolean".to_owned()),
        Kind::Int => value
            .as_int()
            .map(Value::Integer)
            .ok_or_else(|| "the stored value is not an integer".to_owned()),
        Kind::Enum(enum_name) => {
            let (stored_name, item) = value
                .as_enum()
                .ok_or_else(|| "the stored value is not an enum item".to_owned())?;
            if stored_name != enum_name {
                return Err(format!("the stored value is not an Enum.{enum_name} item"));
            }
            enum_item_by_value(lua, host, enum_name, item).map(Value::UserData)
        }
        Kind::NumberRange => {
            let (min, max) = value
                .as_number_range()
                .ok_or_else(|| "the stored value is not a NumberRange".to_owned())?;
            let range = rbx_math::NumberRange::try_new(min, max)
                .unwrap_or_else(|_| rbx_math::NumberRange::new(min.min(max)));
            crate::datatypes::create_userdata(lua, range)
                .map(Value::UserData)
                .map_err(|error| error.to_string())
        }
    }
}

/// Reads one accessor argument as the typed setting value.
fn lua_to_setting(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    kind: Kind,
    value: &Value,
) -> Result<PlaceSettingValue, String> {
    match kind {
        Kind::Bool => match value {
            Value::Boolean(value) => Ok(PlaceSettingValue::Bool(*value)),
            other => Err(format!("boolean expected, got {}", other.type_name())),
        },
        Kind::Int => match value {
            Value::Integer(value) => Ok(PlaceSettingValue::Int(*value)),
            Value::Number(value) if value.is_finite() => Ok(PlaceSettingValue::Int(*value as i64)),
            other => Err(format!("number expected, got {}", other.type_name())),
        },
        Kind::Enum(enum_name) => {
            let Value::UserData(userdata) = value else {
                return Err(format!("Enum.{enum_name} expected"));
            };
            let item = userdata
                .borrow::<crate::enum_api::EnumItemData>()
                .map_err(|_| format!("Enum.{enum_name} expected"))?;
            if item.enum_name != enum_name {
                return Err(format!(
                    "Enum.{enum_name} expected, got Enum.{}",
                    item.enum_name
                ));
            }
            Ok(PlaceSettingValue::enumeration(enum_name, item.value))
        }
        Kind::NumberRange => {
            let Value::UserData(userdata) = value else {
                return Err("NumberRange expected".to_owned());
            };
            let range = userdata
                .borrow::<crate::datatypes::LuaType<rbx_math::NumberRange>>()
                .map_err(|_| "NumberRange expected".to_owned())?;
            let _ = (lua, host);
            Ok(PlaceSettingValue::NumberRange {
                min: range.min(),
                max: range.max(),
            })
        }
    }
}

/// The `Enum.<name>.<item>` userdata carrying `value`.
fn enum_item_by_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enum_name: &str,
    value: u32,
) -> Result<AnyUserData, String> {
    let items = host
        .borrow()
        .metadata
        .enum_items(enum_name)
        .ok_or_else(|| format!("Enum.{enum_name} is not declared"))?;
    let item_name = items
        .iter()
        .find(|(_, item)| *item == value)
        .map(|(name, _)| name.clone())
        .ok_or_else(|| format!("Enum.{enum_name} has no item with value {value}"))?;
    crate::enum_api::item_value(lua, host, enum_name, &item_name).map_err(|error| error.to_string())
}
