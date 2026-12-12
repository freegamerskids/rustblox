//! `HumanoidDescription`, `Humanoid` appearance and `Players` avatar methods.
//!
//! The field storage of a `HumanoidDescription` is ordinary instance
//! properties, but the methods and events are host logic: emotes and layered
//! accessories live in the hidden string properties, while applying a
//! description and building an avatar model are engine operations delegated
//! to the [`CharacterService`](crate::CharacterService).
//!
//! The emote bookkeeping uses rustblox's own serialization inside
//! `EmotesDataInternal` and `EquippedEmotesDataInternal`: one entry per line,
//! `name<TAB>id,id,...` for emotes and `slot<TAB>name` for equipped emotes.
//! The property values are never script-visible, and a place that serializes a
//! description keeps its data. See `docs/spec/humanoid-character.md` 3.9.5.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value, Variadic};
use rbx_math::Color3;
use rbx_variant::{Ref, Variant};

use crate::character::{AvatarInfoValue, CharacterError, CharacterService, DescriptionFields};
use crate::enum_api;
use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::{self, InstanceData};
use crate::signal_api;
use crate::world::{EventArg, SignalEmission};

/// The `HumanoidDescription` methods implemented here.
const DESCRIPTION_METHODS: [&str; 8] = [
    "AddEmote",
    "GetAccessories",
    "GetEmotes",
    "GetEquippedEmotes",
    "RemoveEmote",
    "SetAccessories",
    "SetEmotes",
    "SetEquippedEmotes",
];

/// The description-related `Humanoid` methods implemented here.
const HUMANOID_METHODS: [&str; 14] = [
    "AddAccessory",
    "ApplyDescription",
    "ApplyDescriptionAsync",
    "ApplyDescriptionReset",
    "ApplyDescriptionResetAsync",
    "BuildRigFromAttachments",
    "GetAccessories",
    "GetAppliedDescription",
    "GetDescription",
    "PlayEmote",
    "PlayEmoteAsync",
    "RemoveAccessories",
    "RemoveAccessoriesAsync",
    "RemoveDescription",
];

/// The legacy status, rig-query and animation-query `Humanoid` methods.
///
/// `AddStatus`/`HasStatus`/`RemoveStatus`/`GetStatuses` and the custom-status
/// forms are the documented `Status` folder bookkeeping
/// (`docs/spec/humanoid-character.md` 3.8.3); `GetBodyPartR15`, `GetLimb` and
/// `ReplaceBodyPartR15` read and rewrite the R15 rig topology of 3.3.2;
/// `GetCanCollideOnDeath` answers the documented no-avatar-rules case;
/// `ApplyAvatarRulesAsync` type-checks its argument and applies nothing;
/// `GetPlayingAnimationTracks` forwards to the character's `Animator`.
const HUMANOID_STATUS_METHODS: [&str; 13] = [
    "AddCustomStatus",
    "AddStatus",
    "ApplyAvatarRulesAsync",
    "GetBodyPartR15",
    "GetCanCollideOnDeath",
    "GetLimb",
    "GetPlayingAnimationTracks",
    "GetStatuses",
    "HasCustomStatus",
    "HasStatus",
    "RemoveCustomStatus",
    "RemoveStatus",
    "ReplaceBodyPartR15",
];

/// The avatar-related `Players` methods implemented here.
const PLAYERS_METHODS: [&str; 7] = [
    "CreateHumanoidModelFromDescription",
    "CreateHumanoidModelFromDescriptionAsync",
    "CreateHumanoidModelFromUserId",
    "CreateHumanoidModelFromUserIdAsync",
    "GetCharacterAppearanceInfoAsync",
    "GetHumanoidDescriptionFromUserId",
    "GetHumanoidDescriptionFromUserIdAsync",
];

/// The description-related `Player` methods implemented here.
const PLAYER_METHODS: [&str; 2] = [
    "LoadCharacterWithHumanoidDescription",
    "LoadCharacterWithHumanoidDescriptionAsync",
];

/// Installs the description and avatar method functions.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: HashMap<&'static str, Function> = HashMap::new();

    methods.insert(
        "GetEmotes",
        lua.create_function(|lua, this: AnyUserData| {
            let (description, host) = instance_self(&this, "GetEmotes")?;
            let emotes = parse_emotes(&string_property(&description, "EmotesDataInternal"));
            let table = lua.create_table()?;
            for (name, ids) in emotes {
                let list = lua.create_table()?;
                for (index, id) in ids.into_iter().enumerate() {
                    list.raw_set(index + 1, id)?;
                }
                table.raw_set(name, list)?;
            }
            let _ = host;
            Ok(table)
        })?,
    );
    methods.insert(
        "SetEmotes",
        lua.create_function(|lua, (this, emotes): (AnyUserData, Table)| {
            let (_description, host) = instance_self(&this, "SetEmotes")?;
            let mut entries = Vec::new();
            for pair in emotes.pairs::<Value, Value>() {
                let (key, value) = pair?;
                let Value::String(name) = key else {
                    continue;
                };
                let name = name.to_str()?.to_string();
                let mut ids = Vec::new();
                if let Value::Table(list) = value {
                    for id in list.sequence_values::<Value>() {
                        ids.push(lua_integer(&id?, "SetEmotes")?);
                    }
                }
                entries.push((name, ids));
            }
            write_emotes(lua, &this, &host, entries, true)
        })?,
    );
    methods.insert(
        "AddEmote",
        lua.create_function(
            |lua, (this, name, asset_id): (AnyUserData, String, Value)| {
                let (_description, host) = instance_self(&this, "AddEmote")?;
                let asset_id = lua_integer(&asset_id, "AddEmote")?;
                let mut entries =
                    parse_emotes(&string_property(&instance_of(&this)?, "EmotesDataInternal"));
                match entries.iter_mut().find(|(existing, _)| *existing == name) {
                    Some((_, ids)) => {
                        if !ids.contains(&asset_id) {
                            ids.push(asset_id);
                        }
                    }
                    None => entries.push((name, vec![asset_id])),
                }
                write_emotes(lua, &this, &host, entries, true)
            },
        )?,
    );
    methods.insert(
        "RemoveEmote",
        lua.create_function(|lua, (this, name): (AnyUserData, String)| {
            let (_description, host) = instance_self(&this, "RemoveEmote")?;
            let mut entries =
                parse_emotes(&string_property(&instance_of(&this)?, "EmotesDataInternal"));
            let before = entries.len();
            entries.retain(|(existing, _)| *existing != name);
            if entries.len() == before {
                return Ok(());
            }
            write_emotes(lua, &this, &host, entries, true)
        })?,
    );
    methods.insert(
        "GetEquippedEmotes",
        lua.create_function(|lua, this: AnyUserData| {
            let (description, host) = instance_self(&this, "GetEquippedEmotes")?;
            let equipped =
                parse_equipped(&string_property(&description, "EquippedEmotesDataInternal"));
            let table = lua.create_table()?;
            for (index, (slot, name)) in equipped.into_iter().enumerate() {
                let entry = lua.create_table()?;
                entry.raw_set("Slot", slot)?;
                entry.raw_set("Name", name)?;
                table.raw_set(index + 1, entry)?;
            }
            let _ = host;
            Ok(table)
        })?,
    );
    methods.insert(
        "SetEquippedEmotes",
        lua.create_function(|lua, (this, list): (AnyUserData, Table)| {
            let (_description, host) = instance_self(&this, "SetEquippedEmotes")?;
            let mut equipped = Vec::new();
            let mut slot = 1_i64;
            for item in list.sequence_values::<Value>() {
                match item? {
                    Value::String(name) => {
                        equipped.push((slot, name.to_str()?.to_string()));
                        slot += 1;
                    }
                    Value::Table(entry) => {
                        let name = match entry.get::<Value>("Name")? {
                            Value::String(name) => name.to_str()?.to_string(),
                            Value::Nil => String::new(),
                            other => {
                                return Err(mlua::Error::RuntimeError(format!(
                                    "invalid Name in SetEquippedEmotes ({})",
                                    other.type_name()
                                )));
                            }
                        };
                        let entry_slot = match entry.get::<Value>("Slot")? {
                            Value::Integer(value) => value,
                            Value::Number(value) if value.fract() == 0.0 => value as i64,
                            Value::Nil => slot,
                            other => {
                                return Err(mlua::Error::RuntimeError(format!(
                                    "invalid Slot in SetEquippedEmotes ({})",
                                    other.type_name()
                                )));
                            }
                        };
                        slot = entry_slot + 1;
                        equipped.push((entry_slot, name));
                    }
                    Value::Nil => {}
                    other => {
                        return Err(mlua::Error::RuntimeError(format!(
                            "invalid entry in SetEquippedEmotes ({})",
                            other.type_name()
                        )));
                    }
                }
            }
            equipped.sort_by_key(|(slot, _)| *slot);
            write_equipped(lua, &this, &host, equipped, true)
        })?,
    );
    methods.insert(
        "GetAccessories",
        lua.create_function(|lua, (this, include_rigid): (AnyUserData, Option<bool>)| {
            let (description, host) = instance_self(&this, "GetAccessories")?;
            let include_rigid = include_rigid.unwrap_or(false);
            let entries = parse_layered(&string_property(&description, "AccessoryBlob"));
            let table = lua.create_table()?;
            let mut index = 1;
            for entry in entries {
                table.raw_set(index, accessory_table(lua, &host, &entry)?)?;
                index += 1;
            }
            if include_rigid {
                for entry in rigid_entries(&description) {
                    table.raw_set(index, accessory_table(lua, &host, &entry)?)?;
                    index += 1;
                }
            }
            let _ = include_rigid;
            Ok(table)
        })?,
    );
    methods.insert(
        "SetAccessories",
        lua.create_function(
            |lua, (this, accessories, include_rigid): (AnyUserData, Table, Option<bool>)| {
                let (description, host) = instance_self(&this, "SetAccessories")?;
                let include_rigid = include_rigid.unwrap_or(false);
                let mut rigid: [Vec<i64>; 8] = std::array::from_fn(|_| Vec::new());
                let mut layered = Vec::new();
                for item in accessories.sequence_values::<Value>() {
                    let Value::Table(entry) = item? else {
                        continue;
                    };
                    let asset_id = lua_integer(&entry.get::<Value>("AssetId")?, "SetAccessories")?;
                    let accessory_type =
                        enum_number(&entry.get::<Value>("AccessoryType")?).unwrap_or(0);
                    let order = entry.get::<Value>("Order")?;
                    let puffiness = match entry.get::<Value>("Puffiness")? {
                        Value::Number(value) => value as f32,
                        Value::Integer(value) => value as f32,
                        _ => 0.0,
                    };
                    if let Ok(order) = lua_integer(&order, "SetAccessories") {
                        layered.push(LayeredAccessory {
                            asset_id,
                            accessory_type,
                            order,
                            puffiness,
                            is_layered: true,
                        });
                    } else if include_rigid && let Some(index) = accessory_slot(accessory_type) {
                        rigid[index].push(asset_id);
                    }
                }
                for (index, ids) in rigid.into_iter().enumerate() {
                    let text = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
                    set_property(
                        &description,
                        accessory_property(index),
                        Variant::String(text),
                    )
                    .map_err(lua_error)?;
                }
                let blob = serialize_layered(&layered);
                set_property(&description, "AccessoryBlob", Variant::String(blob))
                    .map_err(lua_error)?;
                let _ = lua;
                let _ = host;
                Ok(())
            },
        )?,
    );

    // Humanoid description operations.
    methods.insert(
        "GetAppliedDescription",
        lua.create_function(|lua, this: AnyUserData| {
            let (humanoid, host) = instance_self(&this, "GetAppliedDescription")?;
            let fields = call_service_value(&host, move |service| {
                service.humanoid_applied_description(humanoid.referent())
            })?;
            let Some(fields) = fields else {
                return Ok(Value::Nil);
            };
            let dom = host.borrow().dom.clone();
            let instance = dom
                .create_for_load("HumanoidDescription")
                .map_err(lua_error)?;
            write_fields(&instance, &fields).map_err(lua_error)?;
            Ok(Value::UserData(instance_api::instance_value(
                lua, &host, &instance,
            )?))
        })?,
    );
    methods.insert(
        "GetDescription",
        lua.create_function(|lua, this: AnyUserData| {
            let (humanoid, host) = instance_self(&this, "GetDescription")?;
            let fields = call_service_value(&host, move |service| {
                service.humanoid_applied_description(humanoid.referent())
            })?;
            let Some(fields) = fields else {
                return Ok(Value::Nil);
            };
            let dom = host.borrow().dom.clone();
            let instance = dom
                .create_for_load("HumanoidDescription")
                .map_err(lua_error)?;
            write_fields(&instance, &fields).map_err(lua_error)?;
            Ok(Value::UserData(instance_api::instance_value(
                lua, &host, &instance,
            )?))
        })?,
    );
    for name in [
        "ApplyDescriptionAsync",
        "ApplyDescription",
        "ApplyDescriptionResetAsync",
        "ApplyDescriptionReset",
    ] {
        let reset = name.contains("Reset");
        methods.insert(
            name,
            lua.create_function(move |lua, (this, description, _verify): (AnyUserData, Value, Option<Value>)| {
                let (humanoid, host) = instance_self(&this, name)?;
                let Value::UserData(description) = description else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to '{name}' (HumanoidDescription expected, got {})",
                        description.type_name()
                    )));
                };
                let description = description
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(format!(
                            "invalid argument #1 to '{name}' (HumanoidDescription expected)"
                        ))
                    })?
                    .instance
                    .clone();
                if description.class_name() != "HumanoidDescription" {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to '{name}' (HumanoidDescription expected, got {})",
                        description.class_name()
                    )));
                }
                let fields = read_fields(&description).map_err(lua_error)?;
                let humanoid_ref = humanoid.referent();
                let emissions = call_service_emissions(&host, move |service| {
                    service.humanoid_apply_description(humanoid_ref, &fields, reset)
                })?;
                // `ApplyDescriptionFinished` carries the argument instance.
                let mut emissions = emissions;
                emissions.push(SignalEmission {
                    instance: humanoid_ref,
                    target: crate::world::SignalTarget::Named("ApplyDescriptionFinished".to_owned()),
                    args: vec![EventArg::Instance(Some(description.referent()))],
                });
                crate::character_api::fire_emissions(lua, &host, &emissions)?;
                Ok(())
            })?,
        );
    }
    methods.insert(
        "AddAccessory",
        lua.create_function(|lua, (this, accessory): (AnyUserData, Value)| {
            let (humanoid, host) = instance_self(&this, "AddAccessory")?;
            let accessory = instance_ref(&accessory, "AddAccessory")?;
            let emissions = call_service_emissions(&host, move |service| {
                service.humanoid_add_accessory(humanoid.referent(), accessory)
            })?;
            crate::character_api::fire_emissions(lua, &host, &emissions)?;
            Ok(())
        })?,
    );
    methods.insert(
        "BuildRigFromAttachments",
        lua.create_function(|lua, this: AnyUserData| {
            let (humanoid, host) = instance_self(&this, "BuildRigFromAttachments")?;
            let emissions = call_service_emissions(&host, move |service| {
                service.humanoid_build_rig_from_attachments(humanoid.referent())
            })?;
            crate::character_api::fire_emissions(lua, &host, &emissions)?;
            Ok(())
        })?,
    );
    methods.insert(
        "GetAccessories",
        lua.create_function(|lua, this: AnyUserData| {
            let (humanoid, host) = instance_self(&this, "GetAccessories")?;
            let Some(model) = humanoid.parent() else {
                return lua.create_table();
            };
            let table = lua.create_table()?;
            let mut index = 1;
            for descendant in model.descendants() {
                if !crate::host::is_a(
                    host.borrow().metadata.as_ref(),
                    descendant.class_name(),
                    "Accessory",
                ) {
                    continue;
                }
                table.raw_set(
                    index,
                    Value::UserData(instance_api::instance_value(lua, &host, &descendant)?),
                )?;
                index += 1;
            }
            Ok(table)
        })?,
    );
    for name in ["RemoveAccessories", "RemoveAccessoriesAsync"] {
        methods.insert(
            name,
            lua.create_function(move |lua, this: AnyUserData| {
                let (humanoid, host) = instance_self(&this, name)?;
                let Some(model) = humanoid.parent() else {
                    return Ok(());
                };
                let dom = host.borrow().dom.clone();
                for descendant in model.descendants() {
                    if crate::host::is_a(
                        host.borrow().metadata.as_ref(),
                        descendant.class_name(),
                        "Accessory",
                    ) {
                        let _ = dom.without_event_observer(|| descendant.destroy());
                    }
                }
                let _ = lua;
                Ok(())
            })?,
        );
    }
    methods.insert(
        "RemoveDescription",
        lua.create_function(|lua, this: AnyUserData| {
            let (humanoid, host) = instance_self(&this, "RemoveDescription")?;
            let humanoid_ref = humanoid.referent();
            let fields = call_service_value(&host, move |service| {
                service.humanoid_applied_description(humanoid_ref)
            })?;
            let Some(_fields) = fields else {
                return Ok(());
            };
            let emissions = call_service_emissions(&host, move |service| {
                service.humanoid_apply_description(
                    humanoid_ref,
                    &DescriptionFields::default(),
                    true,
                )
            })?;
            crate::character_api::fire_emissions(lua, &host, &emissions)?;
            Ok(())
        })?,
    );
    for name in ["PlayEmote", "PlayEmoteAsync"] {
        methods.insert(
            name,
            lua.create_function(move |lua, (this, emote): (AnyUserData, String)| {
                let (humanoid, host) = instance_self(&this, name)?;
                let (played, emissions) = call_service_value(&host, move |service| {
                    service.humanoid_play_emote(humanoid.referent(), &emote)
                })?;
                crate::character_api::fire_emissions(lua, &host, &emissions)?;
                Ok(played)
            })?,
        );
    }

    // Players avatar methods.
    for name in [
        "CreateHumanoidModelFromDescription",
        "CreateHumanoidModelFromDescriptionAsync",
    ] {
        methods.insert(
            name,
            lua.create_function(move |lua, (_this, description, rig_type): (AnyUserData, Value, Value)| {
                let host = _this
                    .borrow::<InstanceData>()
                    .map_err(|_| mlua::Error::RuntimeError(format!("{name} expects a Players instance")))?
                    .host
                    .clone();
                let Value::UserData(description) = description else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to '{name}' (HumanoidDescription expected, got {})",
                        description.type_name()
                    )));
                };
                let description = description
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(format!(
                            "invalid argument #1 to '{name}' (HumanoidDescription expected)"
                        ))
                    })?
                    .instance
                    .clone();
                if description.class_name() != "HumanoidDescription" {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to '{name}' (HumanoidDescription expected)"
                    )));
                }
                let rig_type = enum_number(&rig_type).unwrap_or(0);
                let fields = read_fields(&description).map_err(lua_error)?;
                let model = call_service_value(&host, move |service| {
                    service.players_create_humanoid_model(&fields, rig_type)
                })?;
                instance_value_or_nil(lua, &host, model)
            })?,
        );
    }
    for name in [
        "CreateHumanoidModelFromUserId",
        "CreateHumanoidModelFromUserIdAsync",
    ] {
        methods.insert(
            name,
            lua.create_function(move |lua, (this, user_id): (AnyUserData, Value)| {
                let host = this
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(format!("{name} expects a Players instance"))
                    })?
                    .host
                    .clone();
                let user_id = lua_integer(&user_id, name)?;
                let model = call_service_value(&host, move |service| {
                    service.players_create_humanoid_model_from_user_id(user_id)
                })?;
                instance_value_or_nil(lua, &host, model)
            })?,
        );
    }
    for name in [
        "GetHumanoidDescriptionFromUserId",
        "GetHumanoidDescriptionFromUserIdAsync",
    ] {
        methods.insert(
            name,
            lua.create_function(move |lua, (this, user_id): (AnyUserData, Value)| {
                let host = this
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(format!("{name} expects a Players instance"))
                    })?
                    .host
                    .clone();
                let user_id = lua_integer(&user_id, name)?;
                let fields = call_service_value(&host, move |service| {
                    service.players_description_from_user_id(user_id)
                })?;
                let Some(fields) = fields else {
                    return Ok(Value::Nil);
                };
                let dom = host.borrow().dom.clone();
                let instance = dom
                    .create_for_load("HumanoidDescription")
                    .map_err(lua_error)?;
                write_fields(&instance, &fields).map_err(lua_error)?;
                Ok(Value::UserData(instance_api::instance_value(
                    lua, &host, &instance,
                )?))
            })?,
        );
    }
    methods.insert(
        "GetCharacterAppearanceInfoAsync",
        lua.create_function(|lua, (this, user_id): (AnyUserData, Value)| {
            let host = this
                .borrow::<InstanceData>()
                .map_err(|_| {
                    mlua::Error::RuntimeError(
                        "GetCharacterAppearanceInfoAsync expects a Players instance".to_owned(),
                    )
                })?
                .host
                .clone();
            let user_id = lua_integer(&user_id, "GetCharacterAppearanceInfoAsync")?;
            let info = call_service_value(&host, move |service| {
                service.players_appearance_info(user_id)
            })?;
            match info {
                Some(info) => avatar_info_value(lua, &info),
                None => Ok(Value::Nil),
            }
        })?,
    );

    // Player character loading with an explicit description.
    for name in [
        "LoadCharacterWithHumanoidDescription",
        "LoadCharacterWithHumanoidDescriptionAsync",
    ] {
        methods.insert(
            name,
            lua.create_function(move |lua, (_this, description): (AnyUserData, Value)| {
                let player = _this
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(format!("{name} expects a Player instance"))
                    })?
                    .instance
                    .clone();
                let host = _this
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(format!("{name} expects a Player instance"))
                    })?
                    .host
                    .clone();
                let Value::UserData(description) = description else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to '{name}' (HumanoidDescription expected, got {})",
                        description.type_name()
                    )));
                };
                let description = description
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(format!(
                            "invalid argument #1 to '{name}' (HumanoidDescription expected)"
                        ))
                    })?
                    .instance
                    .clone();
                let fields = read_fields(&description).map_err(lua_error)?;
                let emissions = call_service_emissions(&host, move |service| {
                    service.player_load_character_with_description(player.referent(), &fields)
                })?;
                crate::character_api::fire_emissions(lua, &host, &emissions)?;
                Ok(())
            })?,
        );
    }

    // Legacy status bookkeeping, the R15 rig queries and the deprecated
    // animation query. `docs/spec/humanoid-character.md` 3.8.3 and 3.3.2 own
    // the folder layout and the name tables.
    methods.insert(
        "AddStatus",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, args) = humanoid_args(args, "AddStatus")?;
            let (humanoid, host) = instance_self(&this, "AddStatus")?;
            let status = status_arg(&host, args.first(), "AddStatus")?;
            add_status(lua, &host, &humanoid, &status.0, false, Some(status.1))
        })?,
    );
    methods.insert(
        "AddCustomStatus",
        lua.create_function(|lua, (this, name): (AnyUserData, String)| {
            let (humanoid, host) = instance_self(&this, "AddCustomStatus")?;
            add_status(lua, &host, &humanoid, &name, true, None)
        })?,
    );
    methods.insert(
        "HasStatus",
        lua.create_function(|_, args: Variadic<Value>| {
            let (this, args) = humanoid_args(args, "HasStatus")?;
            let (humanoid, host) = instance_self(&this, "HasStatus")?;
            let status = status_arg(&host, args.first(), "HasStatus")?;
            Ok(status_folder(&humanoid)
                .is_some_and(|folder| status_child(&folder, &status.0).is_some()))
        })?,
    );
    methods.insert(
        "HasCustomStatus",
        lua.create_function(|_, (this, name): (AnyUserData, String)| {
            let (humanoid, _) = instance_self(&this, "HasCustomStatus")?;
            Ok(status_folder(&humanoid)
                .is_some_and(|folder| status_child(&folder, &name).is_some()))
        })?,
    );
    methods.insert(
        "RemoveStatus",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (this, args) = humanoid_args(args, "RemoveStatus")?;
            let (humanoid, host) = instance_self(&this, "RemoveStatus")?;
            let status = status_arg(&host, args.first(), "RemoveStatus")?;
            remove_status(lua, &host, &humanoid, &status.0, false, Some(status.1))
        })?,
    );
    methods.insert(
        "RemoveCustomStatus",
        lua.create_function(|lua, (this, name): (AnyUserData, String)| {
            let (humanoid, host) = instance_self(&this, "RemoveCustomStatus")?;
            remove_status(lua, &host, &humanoid, &name, true, None)
        })?,
    );
    methods.insert(
        "GetStatuses",
        lua.create_function(|lua, this: AnyUserData| {
            let (humanoid, _) = instance_self(&this, "GetStatuses")?;
            let table = lua.create_table()?;
            if let Some(folder) = status_folder(&humanoid) {
                let mut index = 1;
                for child in folder.children() {
                    if child.class_name() != "BoolValue" {
                        continue;
                    }
                    table.raw_set(index, lua.create_string(child.name())?)?;
                    index += 1;
                }
            }
            Ok(Value::Table(table))
        })?,
    );
    methods.insert(
        "GetBodyPartR15",
        lua.create_function(|lua, (this, part): (AnyUserData, Value)| {
            let (humanoid, host) = instance_self(&this, "GetBodyPartR15")?;
            let body_part = match part {
                Value::UserData(userdata) => {
                    let part = userdata.borrow::<InstanceData>().map_err(|_| {
                        mlua::Error::RuntimeError(
                            "invalid argument #1 to 'GetBodyPartR15' (Instance expected)"
                                .to_owned(),
                        )
                    })?;
                    let is_model_part = part
                        .instance
                        .parent()
                        .zip(humanoid.parent())
                        .is_some_and(|(parent, model)| parent.referent() == model.referent());
                    if is_model_part && part.instance.is_a("BasePart") {
                        body_part_value(&part.instance.name())
                    } else {
                        "Unknown"
                    }
                }
                _ => "Unknown",
            };
            Ok(Value::UserData(enum_api::item_value(
                lua,
                &host,
                "BodyPartR15",
                body_part,
            )?))
        })?,
    );
    methods.insert(
        "GetLimb",
        lua.create_function(|lua, (this, part): (AnyUserData, Value)| {
            let (humanoid, host) = instance_self(&this, "GetLimb")?;
            let Value::UserData(userdata) = part else {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'GetLimb' (Instance expected)".to_owned(),
                ));
            };
            let part = userdata
                .borrow::<InstanceData>()
                .map_err(|_| {
                    mlua::Error::RuntimeError(
                        "invalid argument #1 to 'GetLimb' (Instance expected)".to_owned(),
                    )
                })?
                .instance
                .clone();
            let model = humanoid.parent().ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "GetLimb requires the Humanoid to be parented inside a character model"
                        .to_owned(),
                )
            })?;
            if part.parent().map(|parent| parent.referent()) != Some(model.referent()) {
                return Err(mlua::Error::RuntimeError(
                    "GetLimb requires the part to be parented to the Humanoid's parent".to_owned(),
                ));
            }
            Ok(Value::UserData(enum_api::item_value(
                lua,
                &host,
                "Limb",
                limb_value(&part.name()),
            )?))
        })?,
    );
    methods.insert(
        "ReplaceBodyPartR15",
        lua.create_function(
            |lua, (this, body_part, part): (AnyUserData, Value, Value)| {
                let (humanoid, host) = instance_self(&this, "ReplaceBodyPartR15")?;
                let body_part = enum_number(&body_part).ok_or_else(|| {
                    mlua::Error::RuntimeError(
                        "invalid argument #1 to 'ReplaceBodyPartR15' (BodyPartR15 expected)"
                            .to_owned(),
                    )
                })?;
                let Some(name) = body_part_name(body_part) else {
                    return Ok(false);
                };
                let Value::UserData(userdata) = part else {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #2 to 'ReplaceBodyPartR15' (BasePart expected)"
                            .to_owned(),
                    ));
                };
                let part = userdata
                    .borrow::<InstanceData>()
                    .map_err(|_| {
                        mlua::Error::RuntimeError(
                            "invalid argument #2 to 'ReplaceBodyPartR15' (BasePart expected)"
                                .to_owned(),
                        )
                    })?
                    .instance
                    .clone();
                if !part.is_a("BasePart") {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #2 to 'ReplaceBodyPartR15' (BasePart expected)"
                            .to_owned(),
                    ));
                }
                let Some(model) = humanoid.parent() else {
                    return Ok(false);
                };
                let existing = model
                    .descendants()
                    .into_iter()
                    .find(|descendant| descendant.name() == name && descendant.is_a("BasePart"));
                let Some(existing) = existing else {
                    return Ok(false);
                };
                if existing.referent() != part.referent() {
                    let _ = existing.destroy();
                    part.set_name(name)
                        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                    part.set_parent(Some(&model))
                        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                }
                let humanoid_ref = humanoid.referent();
                let emissions = call_service_emissions(&host, move |service| {
                    service.humanoid_build_rig_from_attachments(humanoid_ref)
                })?;
                crate::character_api::fire_emissions(lua, &host, &emissions)?;
                Ok(true)
            },
        )?,
    );
    methods.insert(
        "GetCanCollideOnDeath",
        lua.create_function(|_, (this, part, fallback): (AnyUserData, Value, Value)| {
            let (humanoid, host) = instance_self(&this, "GetCanCollideOnDeath")?;
            let _ = &humanoid;
            let Value::UserData(userdata) = part else {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'GetCanCollideOnDeath' (BasePart expected, got nil)"
                        .to_owned(),
                ));
            };
            let part = userdata
                .borrow::<InstanceData>()
                .map_err(|_| {
                    mlua::Error::RuntimeError(
                        "invalid argument #1 to 'GetCanCollideOnDeath' (BasePart expected)"
                            .to_owned(),
                    )
                })?
                .instance
                .clone();
            let fallback = match fallback {
                Value::Boolean(value) => value,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #2 to 'GetCanCollideOnDeath' (boolean expected, got {})",
                        other.type_name()
                    )));
                }
            };
            // This client installs no avatar collision rules, so every part
            // answers its fallback; the reference documents that as the
            // "rules leave the normal Dead state in control" case.
            let _ = (&part, &host);
            Ok(fallback)
        })?,
    );
    methods.insert(
        "ApplyAvatarRulesAsync",
        lua.create_function(|_, (this, rules): (AnyUserData, Value)| {
            let (_humanoid, host) = instance_self(&this, "ApplyAvatarRulesAsync")?;
            validate_avatar_rules(&host, &rules, 0)?;
            // rustblox has no avatar asset pipeline or Avatar Settings store;
            // the documented contract is a validated no-op.
            Ok(())
        })?,
    );
    methods.insert(
        "GetPlayingAnimationTracks",
        lua.create_function(|lua, this: AnyUserData| {
            let (humanoid, host) = instance_self(&this, "GetPlayingAnimationTracks")?;
            let Some(animator) = humanoid.find_first_child_of_class("Animator") else {
                return Ok(Value::Table(lua.create_table()?));
            };
            crate::anim_api::playing_tracks_value(lua, &host, &animator)
        })?,
    );

    {
        let mut state = host.borrow_mut();
        state.functions.character_methods.extend(methods);
    }
    Ok(())
}

/// The method function for `instance` and `key`, when this module owns it.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    let allowed = match class {
        "HumanoidDescription" => DESCRIPTION_METHODS.contains(&key),
        "Humanoid" => HUMANOID_METHODS.contains(&key) || HUMANOID_STATUS_METHODS.contains(&key),
        "Players" => PLAYERS_METHODS.contains(&key),
        "Player" => PLAYER_METHODS.contains(&key),
        _ => {
            let humanoid = crate::host::is_a(metadata.as_ref(), class, "Humanoid");
            let description = crate::host::is_a(metadata.as_ref(), class, "HumanoidDescription");
            let players = crate::host::is_a(metadata.as_ref(), class, "Players");
            let player = crate::host::is_a(metadata.as_ref(), class, "Player");
            (humanoid
                && (HUMANOID_METHODS.contains(&key) || HUMANOID_STATUS_METHODS.contains(&key)))
                || (description && DESCRIPTION_METHODS.contains(&key))
                || (players && PLAYERS_METHODS.contains(&key))
                || (player && PLAYER_METHODS.contains(&key))
        }
    };
    if !allowed {
        return None;
    }
    host.borrow().functions.character_methods.get(key).cloned()
}

/// Splits a method call into its receiver and remaining arguments.
fn humanoid_args(args: Variadic<Value>, member: &str) -> mlua::Result<(AnyUserData, Vec<Value>)> {
    let mut values = args.to_vec();
    if values.is_empty() {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} expects an Instance receiver"
        )));
    }
    let this = match values.remove(0) {
        Value::UserData(userdata) => userdata,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} expects an Instance receiver, got {}",
                other.type_name()
            )));
        }
    };
    Ok((this, values))
}

/// Reads an optional `Status` argument, defaulting to `Poison`.
fn status_arg(
    host: &Rc<RefCell<HostState>>,
    value: Option<&Value>,
    member: &str,
) -> mlua::Result<(String, u32)> {
    let number = match value {
        None | Some(Value::Nil) => 0,
        Some(value) => enum_number(value).ok_or_else(|| {
            mlua::Error::RuntimeError(format!(
                "invalid argument #1 to '{member}' (Status expected)"
            ))
        })?,
    };
    let items = host
        .borrow()
        .metadata
        .enum_items("Status")
        .unwrap_or_default();
    let Some((name, _)) = items.iter().find(|(_, item)| *item == number) else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (Status expected)"
        )));
    };
    Ok((name.clone(), number))
}

/// The `Status` folder child of a Humanoid, when it exists.
fn status_folder(humanoid: &rbx_dom::Instance) -> Option<rbx_dom::Instance> {
    humanoid
        .children()
        .into_iter()
        .find(|child| child.class_name() == "Folder" && child.name() == "Status")
}

/// The named `BoolValue` inside the `Status` folder.
fn status_child(folder: &rbx_dom::Instance, name: &str) -> Option<rbx_dom::Instance> {
    folder
        .children()
        .into_iter()
        .find(|child| child.class_name() == "BoolValue" && child.name() == name)
}

/// The `Status` folder, created and parented on demand.
fn ensure_status_folder(
    host: &Rc<RefCell<HostState>>,
    humanoid: &rbx_dom::Instance,
) -> mlua::Result<rbx_dom::Instance> {
    if let Some(folder) = status_folder(humanoid) {
        return Ok(folder);
    }
    let dom = host.borrow().dom.clone();
    let folder = dom
        .new_instance_with_parent("Folder", Some(humanoid))
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    folder
        .set_name("Status")
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    Ok(folder)
}

/// Adds one status entry and fires the matching event.
fn add_status(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    humanoid: &rbx_dom::Instance,
    name: &str,
    custom: bool,
    status_value: Option<u32>,
) -> mlua::Result<bool> {
    let folder = ensure_status_folder(host, humanoid)?;
    if status_child(&folder, name).is_some() {
        return Ok(false);
    }
    let dom = host.borrow().dom.clone();
    let value = dom
        .new_instance_with_parent("BoolValue", Some(&folder))
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    value
        .set_name(name)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    let (event, arg) = if custom {
        (
            "CustomStatusAdded",
            EventArg::Value(Variant::String(name.to_owned())),
        )
    } else {
        (
            "StatusAdded",
            EventArg::Enum {
                enumeration: "Status".to_owned(),
                value: status_value.unwrap_or(0),
            },
        )
    };
    crate::character_api::fire_emissions(
        lua,
        host,
        &[SignalEmission {
            instance: humanoid.referent(),
            target: crate::world::SignalTarget::Named(event.to_owned()),
            args: vec![arg],
        }],
    )?;
    Ok(true)
}

/// Removes one status entry and fires the matching event.
fn remove_status(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    humanoid: &rbx_dom::Instance,
    name: &str,
    custom: bool,
    status_value: Option<u32>,
) -> mlua::Result<bool> {
    let Some(folder) = status_folder(humanoid) else {
        return Ok(false);
    };
    let Some(child) = status_child(&folder, name) else {
        return Ok(false);
    };
    child
        .destroy()
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    let (event, arg) = if custom {
        (
            "CustomStatusRemoved",
            EventArg::Value(Variant::String(name.to_owned())),
        )
    } else {
        (
            "StatusRemoved",
            EventArg::Enum {
                enumeration: "Status".to_owned(),
                value: status_value.unwrap_or(0),
            },
        )
    };
    crate::character_api::fire_emissions(
        lua,
        host,
        &[SignalEmission {
            instance: humanoid.referent(),
            target: crate::world::SignalTarget::Named(event.to_owned()),
            args: vec![arg],
        }],
    )?;
    Ok(true)
}

/// The R15 part name of a `BodyPartR15` value.
fn body_part_name(value: u32) -> Option<&'static str> {
    Some(match value {
        0 => "Head",
        1 => "UpperTorso",
        2 => "LowerTorso",
        3 => "LeftFoot",
        4 => "LeftLowerLeg",
        5 => "LeftUpperLeg",
        6 => "RightFoot",
        7 => "RightLowerLeg",
        8 => "RightUpperLeg",
        9 => "LeftHand",
        10 => "LeftLowerArm",
        11 => "LeftUpperArm",
        12 => "RightHand",
        13 => "RightLowerArm",
        14 => "RightUpperArm",
        15 => "HumanoidRootPart",
        _ => return None,
    })
}

/// The `BodyPartR15` item name of a part name.
fn body_part_value(name: &str) -> &'static str {
    match name {
        "Head" => "Head",
        "UpperTorso" => "UpperTorso",
        "LowerTorso" => "LowerTorso",
        "LeftFoot" => "LeftFoot",
        "LeftLowerLeg" => "LeftLowerLeg",
        "LeftUpperLeg" => "LeftUpperLeg",
        "RightFoot" => "RightFoot",
        "RightLowerLeg" => "RightLowerLeg",
        "RightUpperLeg" => "RightUpperLeg",
        "LeftHand" => "LeftHand",
        "LeftLowerArm" => "LeftLowerArm",
        "LeftUpperArm" => "LeftUpperArm",
        "RightHand" => "RightHand",
        "RightLowerArm" => "RightLowerArm",
        "RightUpperArm" => "RightUpperArm",
        "HumanoidRootPart" => "RootPart",
        _ => "Unknown",
    }
}

/// The `Limb` item name of a part name, for R6 and R15 names.
fn limb_value(name: &str) -> &'static str {
    match name {
        "Head" => "Head",
        "Torso" | "UpperTorso" | "LowerTorso" => "Torso",
        "Left Arm" | "LeftUpperArm" | "LeftLowerArm" | "LeftHand" => "LeftArm",
        "Right Arm" | "RightUpperArm" | "RightLowerArm" | "RightHand" => "RightArm",
        "Left Leg" | "LeftUpperLeg" | "LeftLowerLeg" | "LeftFoot" => "LeftLeg",
        "Right Leg" | "RightUpperLeg" | "RightLowerLeg" | "RightFoot" => "RightLeg",
        _ => "Unknown",
    }
}

/// Validates the `ApplyAvatarRulesAsync` argument tree, which the reference
/// says is checked in full before anything is applied.
fn validate_avatar_rules(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    depth: usize,
) -> mlua::Result<()> {
    if depth > 8 {
        return Err(mlua::Error::RuntimeError(
            "ApplyAvatarRulesAsync: the avatar rules table nests too deeply".to_owned(),
        ));
    }
    match value {
        Value::Nil => Ok(()),
        Value::UserData(userdata) => {
            let data = userdata.borrow::<InstanceData>().map_err(|_| {
                mlua::Error::RuntimeError(
                    "ApplyAvatarRulesAsync expects an AvatarRules instance, a table, or nil"
                        .to_owned(),
                )
            })?;
            let class = data.instance.class_name();
            if class == "AvatarRules" {
                Ok(())
            } else {
                Err(mlua::Error::RuntimeError(format!(
                    "ApplyAvatarRulesAsync expects an AvatarRules instance, got {class}"
                )))
            }
        }
        Value::Table(table) => {
            for pair in table.clone().pairs::<Value, Value>() {
                let (key, entry) = pair?;
                if !matches!(key, Value::String(_)) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "ApplyAvatarRulesAsync: invalid avatar rules key ({})",
                        key.type_name()
                    )));
                }
                validate_avatar_rules(host, &entry, depth + 1)?;
            }
            let _ = host;
            Ok(())
        }
        Value::Boolean(_) | Value::Integer(_) | Value::Number(_) | Value::String(_) => Ok(()),
        other => Err(mlua::Error::RuntimeError(format!(
            "ApplyAvatarRulesAsync: invalid avatar rules value ({})",
            other.type_name()
        ))),
    }
}

/// A parsed emote table entry.
type EmoteEntry = (String, Vec<i64>);

/// One layered-accessory record stored in `AccessoryBlob`.
#[derive(Debug, Clone, PartialEq)]
struct LayeredAccessory {
    asset_id: i64,
    accessory_type: u32,
    order: i64,
    puffiness: f32,
    is_layered: bool,
}

/// Parses the emote table from its owned serialization.
fn parse_emotes(text: &str) -> Vec<EmoteEntry> {
    let mut entries: Vec<EmoteEntry> = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('\t');
        let name = parts.next().unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let ids = parts
            .next()
            .unwrap_or_default()
            .split(',')
            .filter_map(|id| id.trim().parse::<i64>().ok())
            .collect::<Vec<_>>();
        entries.push((name.to_owned(), ids));
    }
    entries
}

/// Serializes the emote table into the owned format.
fn serialize_emotes(entries: &[EmoteEntry]) -> String {
    let mut text = String::new();
    for (name, ids) in entries {
        text.push_str(name);
        text.push('\t');
        text.push_str(&ids.iter().map(i64::to_string).collect::<Vec<_>>().join(","));
        text.push('\n');
    }
    text
}

/// Parses the equipped-emote slots.
fn parse_equipped(text: &str) -> Vec<(i64, String)> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let mut parts = line.split('\t');
        let Ok(slot) = parts.next().unwrap_or_default().parse::<i64>() else {
            continue;
        };
        let name = parts.next().unwrap_or_default().to_owned();
        entries.push((slot, name));
    }
    entries.sort_by_key(|(slot, _)| *slot);
    entries
}

/// Serializes the equipped-emote slots.
fn serialize_equipped(entries: &[(i64, String)]) -> String {
    let mut text = String::new();
    for (slot, name) in entries {
        text.push_str(&slot.to_string());
        text.push('\t');
        text.push_str(name);
        text.push('\n');
    }
    text
}

/// The accessory property for a rigid accessory slot index.
fn accessory_property(index: usize) -> &'static str {
    const PROPERTIES: [&str; 8] = [
        "HairAccessory",
        "HatAccessory",
        "BackAccessory",
        "FrontAccessory",
        "WaistAccessory",
        "NeckAccessory",
        "ShouldersAccessory",
        "FaceAccessory",
    ];
    PROPERTIES[index]
}

/// The rigid slot for an `AccessoryType` value.
fn accessory_slot(value: u32) -> Option<usize> {
    match value {
        2 => Some(0),  // Hair
        1 => Some(1),  // Hat
        7 => Some(2),  // Back
        6 => Some(3),  // Front
        8 => Some(4),  // Waist
        4 => Some(5),  // Neck
        5 => Some(6),  // Shoulder
        3 => Some(7),  // Face
        18 => Some(7), // Eyebrow
        19 => Some(7), // Eyelash
        _ => None,
    }
}

/// The `AccessoryType` value for a rigid slot index.
fn accessory_slot_type(index: usize) -> u32 {
    const TYPES: [u32; 8] = [2, 1, 7, 6, 8, 4, 5, 3];
    TYPES[index]
}

/// Parses the rigid accessory lists from the description's properties.
fn rigid_entries(description: &rbx_dom::Instance) -> Vec<LayeredAccessory> {
    let mut entries = Vec::new();
    for index in 0..8 {
        let text = string_property(description, accessory_property(index));
        for id in text.split(',') {
            let Ok(asset_id) = id.trim().parse::<i64>() else {
                continue;
            };
            if asset_id == 0 {
                continue;
            }
            entries.push(LayeredAccessory {
                asset_id,
                accessory_type: accessory_slot_type(index),
                order: 0,
                puffiness: 0.0,
                is_layered: false,
            });
        }
    }
    entries
}

/// Parses the layered accessory blob.
fn parse_layered(text: &str) -> Vec<LayeredAccessory> {
    let mut entries = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 4 {
            continue;
        }
        let Ok(asset_id) = fields[0].trim().parse::<i64>() else {
            continue;
        };
        let accessory_type = fields[1].trim().parse::<u32>().unwrap_or(0);
        let order = fields[2].trim().parse::<i64>().unwrap_or(0);
        let puffiness = fields[3].trim().parse::<f32>().unwrap_or(0.0);
        entries.push(LayeredAccessory {
            asset_id,
            accessory_type,
            order,
            puffiness,
            is_layered: true,
        });
    }
    entries
}

/// Serializes the layered accessory blob.
fn serialize_layered(entries: &[LayeredAccessory]) -> String {
    let mut text = String::new();
    for entry in entries {
        text.push_str(&entry.asset_id.to_string());
        text.push('\t');
        text.push_str(&entry.accessory_type.to_string());
        text.push('\t');
        text.push_str(&entry.order.to_string());
        text.push('\t');
        text.push_str(&format!("{:.3}", entry.puffiness));
        text.push('\n');
    }
    text
}

/// Builds one accessory-description table.
fn accessory_table(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    entry: &LayeredAccessory,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.raw_set("AssetId", entry.asset_id)?;
    let items = host
        .borrow()
        .metadata
        .enum_items("AccessoryType")
        .unwrap_or_default();
    let value = match items
        .iter()
        .find(|(_, item)| *item == entry.accessory_type)
        .map(|(name, _)| name.clone())
    {
        Some(name) => Value::UserData(enum_api::item_value(lua, host, "AccessoryType", &name)?),
        None => Value::Integer(i64::from(entry.accessory_type)),
    };
    table.raw_set("AccessoryType", value)?;
    table.raw_set("IsLayered", entry.is_layered)?;
    table.raw_set("Order", entry.order)?;
    table.raw_set("Puffiness", entry.puffiness)?;
    Ok(table)
}

/// Converts a nested avatar-info value into a Luau value.
fn avatar_info_value(lua: &Lua, value: &AvatarInfoValue) -> mlua::Result<Value> {
    match value {
        AvatarInfoValue::String(text) => Ok(Value::String(lua.create_string(text)?)),
        AvatarInfoValue::Bool(value) => Ok(Value::Boolean(*value)),
        AvatarInfoValue::Int(value) => Ok(Value::Integer(*value)),
        AvatarInfoValue::Float(value) => Ok(Value::Number(*value)),
        AvatarInfoValue::Array(items) => {
            let table = lua.create_table()?;
            for (index, item) in items.iter().enumerate() {
                table.raw_set(index + 1, avatar_info_value(lua, item)?)?;
            }
            Ok(Value::Table(table))
        }
        AvatarInfoValue::Table(entries) => {
            let table = lua.create_table()?;
            for (key, item) in entries {
                table.raw_set(key.as_str(), avatar_info_value(lua, item)?)?;
            }
            Ok(Value::Table(table))
        }
    }
}

/// Reads every stored field of a `HumanoidDescription` instance.
pub(crate) fn read_fields(
    instance: &rbx_dom::Instance,
) -> Result<DescriptionFields, CharacterError> {
    let float = |name: &str, fallback: f32| match instance.get_property_for_load(name) {
        Some(Variant::Float32(value)) => value,
        Some(Variant::Float64(value)) => value as f32,
        _ => fallback,
    };
    let int = |name: &str| match instance.get_property_for_load(name) {
        Some(Variant::Int64(value)) => value,
        Some(Variant::Int32(value)) => i64::from(value),
        _ => 0,
    };
    let color = |name: &str| match instance.get_property_for_load(name) {
        Some(Variant::Color3(value)) => value,
        _ => Color3::new(0.0, 0.0, 0.0),
    };
    let text = |name: &str| string_property(instance, name);
    Ok(DescriptionFields {
        scales: [
            float("BodyTypeScale", 0.3),
            float("DepthScale", 1.0),
            float("HeightScale", 1.0),
            float("ProportionScale", 1.0),
            float("WidthScale", 1.0),
            float("HeadScale", 1.0),
        ],
        body_parts: [
            int("Head"),
            int("Torso"),
            int("LeftArm"),
            int("RightArm"),
            int("LeftLeg"),
            int("RightLeg"),
        ],
        colors: [
            color("HeadColor"),
            color("TorsoColor"),
            color("LeftArmColor"),
            color("RightArmColor"),
            color("LeftLegColor"),
            color("RightLegColor"),
        ],
        face: int("Face"),
        clothing: [int("Shirt"), int("Pants"), int("GraphicTShirt")],
        accessories: [
            text("HairAccessory"),
            text("HatAccessory"),
            text("BackAccessory"),
            text("FrontAccessory"),
            text("WaistAccessory"),
            text("NeckAccessory"),
            text("ShouldersAccessory"),
            text("FaceAccessory"),
        ],
        animations: [
            int("WalkAnimation"),
            int("RunAnimation"),
            int("JumpAnimation"),
            int("FallAnimation"),
            int("ClimbAnimation"),
            int("IdleAnimation"),
            int("SwimAnimation"),
            int("MoodAnimation"),
        ],
        emotes: text("EmotesDataInternal"),
        equipped_emotes: text("EquippedEmotesDataInternal"),
        accessory_blob: match instance.get_property_for_load("AccessoryBlob") {
            Some(Variant::String(text)) => text,
            _ => String::new(),
        },
        static_facial_animation: matches!(
            instance.get_property_for_load("StaticFacialAnimation"),
            Some(Variant::Bool(true))
        ),
        use_avatar_settings: matches!(
            instance.get_property_for_load("UseAvatarSettings"),
            Some(Variant::Bool(true))
        ),
    })
}

/// Writes every stored field of a `HumanoidDescription` instance.
pub(crate) fn write_fields(
    instance: &rbx_dom::Instance,
    fields: &DescriptionFields,
) -> Result<(), CharacterError> {
    let float = |value: f32| Variant::Float32(value);
    let mut writes: Vec<(&str, Variant)> = vec![
        ("BodyTypeScale", float(fields.scales[0])),
        ("DepthScale", float(fields.scales[1])),
        ("HeightScale", float(fields.scales[2])),
        ("ProportionScale", float(fields.scales[3])),
        ("WidthScale", float(fields.scales[4])),
        ("HeadScale", float(fields.scales[5])),
    ];
    for (name, value) in [
        ("Head", fields.body_parts[0]),
        ("Torso", fields.body_parts[1]),
        ("LeftArm", fields.body_parts[2]),
        ("RightArm", fields.body_parts[3]),
        ("LeftLeg", fields.body_parts[4]),
        ("RightLeg", fields.body_parts[5]),
        ("Face", fields.face),
        ("Shirt", fields.clothing[0]),
        ("Pants", fields.clothing[1]),
        ("GraphicTShirt", fields.clothing[2]),
    ] {
        writes.push((name, Variant::Int64(value)));
    }
    for (name, value) in [
        ("HeadColor", fields.colors[0]),
        ("TorsoColor", fields.colors[1]),
        ("LeftArmColor", fields.colors[2]),
        ("RightArmColor", fields.colors[3]),
        ("LeftLegColor", fields.colors[4]),
        ("RightLegColor", fields.colors[5]),
    ] {
        writes.push((name, Variant::Color3(value)));
    }
    for (index, name) in [
        "HairAccessory",
        "HatAccessory",
        "BackAccessory",
        "FrontAccessory",
        "WaistAccessory",
        "NeckAccessory",
        "ShouldersAccessory",
        "FaceAccessory",
    ]
    .into_iter()
    .enumerate()
    {
        writes.push((name, Variant::String(fields.accessories[index].clone())));
    }
    for (index, name) in [
        "WalkAnimation",
        "RunAnimation",
        "JumpAnimation",
        "FallAnimation",
        "ClimbAnimation",
        "IdleAnimation",
        "SwimAnimation",
        "MoodAnimation",
    ]
    .into_iter()
    .enumerate()
    {
        writes.push((name, Variant::Int64(fields.animations[index])));
    }
    writes.push(("EmotesDataInternal", Variant::String(fields.emotes.clone())));
    writes.push((
        "EquippedEmotesDataInternal",
        Variant::String(fields.equipped_emotes.clone()),
    ));
    writes.push((
        "AccessoryBlob",
        Variant::String(fields.accessory_blob.clone()),
    ));
    writes.push((
        "StaticFacialAnimation",
        Variant::Bool(fields.static_facial_animation),
    ));
    writes.push((
        "UseAvatarSettings",
        Variant::Bool(fields.use_avatar_settings),
    ));
    for (name, value) in writes {
        instance
            .load_property(name, value)
            .map_err(|error| CharacterError::Rejected(error.to_string()))?;
    }
    Ok(())
}

/// Writes the emote table and optionally fires `EmotesChanged`.
fn write_emotes(
    lua: &Lua,
    this: &AnyUserData,
    host: &Rc<RefCell<HostState>>,
    entries: Vec<EmoteEntry>,
    fire: bool,
) -> mlua::Result<()> {
    let description = instance_of(this)?;
    let text = serialize_emotes(&entries);
    set_property(&description, "EmotesDataInternal", Variant::String(text)).map_err(lua_error)?;
    if fire {
        let table = lua.create_table()?;
        for (name, ids) in &entries {
            let list = lua.create_table()?;
            for (index, id) in ids.iter().enumerate() {
                list.raw_set(index + 1, *id)?;
            }
            table.raw_set(name.as_str(), list)?;
        }
        signal_api::fire_named(
            lua,
            host,
            description.referent(),
            "EmotesChanged",
            vec![Value::Table(table)],
        )
        .map_err(lua_error)?;
    }
    Ok(())
}

/// Writes the equipped-emote table and optionally fires `EquippedEmotesChanged`.
fn write_equipped(
    lua: &Lua,
    this: &AnyUserData,
    host: &Rc<RefCell<HostState>>,
    entries: Vec<(i64, String)>,
    fire: bool,
) -> mlua::Result<()> {
    let description = instance_of(this)?;
    set_property(
        &description,
        "EquippedEmotesDataInternal",
        Variant::String(serialize_equipped(&entries)),
    )
    .map_err(lua_error)?;
    if fire {
        let table = lua.create_table()?;
        let sorted = parse_equipped(&serialize_equipped(&entries));
        for (index, (slot, name)) in sorted.iter().enumerate() {
            let entry = lua.create_table()?;
            entry.raw_set("Slot", *slot)?;
            entry.raw_set("Name", name.as_str())?;
            table.raw_set(index + 1, entry)?;
        }
        signal_api::fire_named(
            lua,
            host,
            description.referent(),
            "EquippedEmotesChanged",
            vec![Value::Table(table)],
        )
        .map_err(lua_error)?;
    }
    Ok(())
}

/// Reads a stored string property, falling back to the empty string.
fn string_property(instance: &rbx_dom::Instance, name: &str) -> String {
    match instance.get_property_for_load(name) {
        Some(Variant::String(text)) => text,
        _ => String::new(),
    }
}

/// Writes one property through the ordinary instance path.
fn set_property(
    instance: &rbx_dom::Instance,
    name: &str,
    value: Variant,
) -> Result<(), CharacterError> {
    instance
        .load_property(name, value)
        .map_err(|error| CharacterError::Rejected(error.to_string()))
}

/// Converts a host error into a Luau runtime error.
fn lua_error(error: impl std::fmt::Display) -> mlua::Error {
    mlua::Error::RuntimeError(error.to_string())
}

/// Borrows the instance behind a userdata argument.
fn instance_of(this: &AnyUserData) -> mlua::Result<rbx_dom::Instance> {
    Ok(this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?
        .instance
        .clone())
}

/// Borrows the instance and host behind a userdata argument.
fn instance_self(
    this: &AnyUserData,
    member: &str,
) -> mlua::Result<(rbx_dom::Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects an Instance")))?;
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

/// Turns an instance argument into its referent.
fn instance_ref(value: &Value, member: &str) -> mlua::Result<Ref> {
    match value {
        Value::UserData(userdata) => Ok(userdata
            .borrow::<InstanceData>()
            .map_err(|_| {
                mlua::Error::RuntimeError(format!("invalid instance argument to '{member}'"))
            })?
            .instance
            .referent()),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid instance argument to '{member}' ({})",
            other.type_name()
        ))),
    }
}

/// Reads an integer argument, accepting a whole float.
fn lua_integer(value: &Value, member: &str) -> mlua::Result<i64> {
    match value {
        Value::Integer(value) => Ok(*value),
        Value::Number(value) if value.is_finite() && value.fract() == 0.0 => Ok(*value as i64),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid number argument to '{member}' ({})",
            other.type_name()
        ))),
    }
}

/// Reads an enum item or number.
fn enum_number(value: &Value) -> Option<u32> {
    match value {
        Value::UserData(userdata) if userdata.is::<enum_api::EnumItemData>() => userdata
            .borrow::<enum_api::EnumItemData>()
            .ok()
            .map(|item| item.value),
        Value::Integer(value) => u32::try_from(*value).ok(),
        Value::Number(value) if value.is_finite() && *value >= 0.0 => Some(*value as u32),
        _ => None,
    }
}

/// Converts an optional instance referent into a value.
fn instance_value_or_nil(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    referent: Option<Ref>,
) -> mlua::Result<Value> {
    let Some(referent) = referent else {
        return Ok(Value::Nil);
    };
    let Some(instance) = host.borrow().instance(referent) else {
        return Ok(Value::Nil);
    };
    Ok(Value::UserData(instance_api::instance_value(
        lua, host, &instance,
    )?))
}

/// Calls the character service and returns its value.
fn call_service_value<T>(
    host: &Rc<RefCell<HostState>>,
    call: impl FnOnce(&mut dyn CharacterService) -> Result<T, CharacterError>,
) -> mlua::Result<T> {
    let Some(service) = host.borrow().character.clone() else {
        return Err(mlua::Error::from(ScriptError::from(
            CharacterError::NoService,
        )));
    };
    let result = {
        let mut service = service.borrow_mut();
        call(&mut *service)
    };
    result.map_err(|error| mlua::Error::from(ScriptError::from(error)))
}

/// Calls the character service and returns its signal emissions.
fn call_service_emissions(
    host: &Rc<RefCell<HostState>>,
    call: impl FnOnce(&mut dyn CharacterService) -> Result<Vec<SignalEmission>, CharacterError>,
) -> mlua::Result<Vec<SignalEmission>> {
    call_service_value(host, call)
}
