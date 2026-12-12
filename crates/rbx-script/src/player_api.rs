//! Local `Player`, `Players` and `StarterPlayer` methods.
//!
//! The public class references
//! (`https://create.roblox.com/docs/reference/engine/classes/Player`,
//! `.../Players`, `.../StarterPlayer`) split these members into three groups:
//!
//! - members that read or write local state: the legacy `Player:Save*`/
//!   `Load*` data pair, character appearance helpers, replication foci,
//!   streaming requests, the age-check prompt and `Player:Kick`;
//! - members that need Roblox's web services (friends, groups, avatar
//!   appearance, outfits, bans, user lookups for users not in the server).
//!   Each validates its documented arguments and then raises a typed failure
//!   naming the missing service instead of inventing an answer. A user whose
//!   `Player` is present in the server is answered locally, which is the data
//!   the client already has;
//! - `Players:BanAsync`/`UnbanAsync`, which validate the documented
//!   `BanConfigType` shape before failing.
//!
//! `Player:GetNetworkPing` reports the installed transport's own latency in
//! seconds (the in-process transports measure zero), and `GetJoinData`
//! reports the `DataModel` identity plus the player's user id.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Value};
use rbx_dom::Instance;
use rbx_math::Vector3;
use rbx_variant::{EnumValue, Ref, Variant};

use crate::error::ScriptError;
use crate::host::{HostState, flush};
use crate::instance_api::{self, InstanceData};

/// Installs the methods into the shared service-method table.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: Vec<((&'static str, &'static str), Function)> = Vec::new();

    methods.push((
        ("Player", "GetJoinData"),
        lua.create_function(|lua, this: AnyUserData| {
            let (player, host) = receiver(&this, "Player", "GetJoinData")?;
            let table = lua.create_table()?;
            let place_id = match host.borrow().data_model.get_property("PlaceId") {
                Some(Variant::Int64(value)) => value,
                Some(Variant::Int32(value)) => i64::from(value),
                _ => 0,
            };
            table.set("PlaceId", place_id)?;
            table.set("UserId", user_id(&player).unwrap_or(0))?;
            Ok(table)
        })?,
    ));

    methods.push((
        ("Player", "GetNetworkPing"),
        lua.create_function(|_, this: AnyUserData| {
            let (_, host) = receiver(&this, "Player", "GetNetworkPing")?;
            let milliseconds = host
                .borrow()
                .network
                .as_ref()
                .map(|network| network.borrow().latency_ms())
                .unwrap_or(0.0);
            Ok(milliseconds / 1_000.0)
        })?,
    ));

    methods.push((
        ("Player", "IsVerified"),
        lua.create_function(|_, (this, level): (AnyUserData, Option<Value>)| {
            let (_, host) = receiver(&this, "Player", "IsVerified")?;
            if host.borrow().kind == crate::ScriptContextKind::Client {
                return Err(mlua::Error::RuntimeError(
                    "Player:IsVerified can only be called from the server".to_owned(),
                ));
            }
            if let Some(level) = level {
                enum_argument(&level, "VerifiedLevel", "IsVerified", 1)?;
            }
            // Verification uses real-world signals that the local client does
            // not have; the reference client also answers false in Studio.
            Ok(false)
        })?,
    ));

    methods.push((
        ("Player", "Kick"),
        lua.create_function(|lua, (this, message): (AnyUserData, Option<Value>)| {
            let (player, host) = receiver(&this, "Player", "Kick")?;
            let message = match message {
                None | Some(Value::Nil) => None,
                Some(value) => Some(string_argument(&value, "Kick", 1)?),
            };
            // The server discards a message longer than 500 bytes and shows
            // its default notice instead. The local session has no notice
            // screen, so the clamped message is only carried to the transport.
            let message = message.filter(|text| text.len() <= 500);
            if host.borrow().kind == crate::ScriptContextKind::Client {
                let local = local_player(&host);
                if local != Some(player.referent()) {
                    return Err(mlua::Error::RuntimeError(
                        "Player:Kick can only kick the local player from a LocalScript".to_owned(),
                    ));
                }
                let kicked = host.borrow().network.as_ref().is_some_and(|network| {
                    network
                        .borrow_mut()
                        .kick_player(player.referent(), message.as_deref())
                });
                if !kicked {
                    return Err(mlua::Error::RuntimeError(
                        "Player:Kick cannot disconnect the local client in the local engine"
                            .to_owned(),
                    ));
                }
                return Ok(());
            }
            let kicked = host.borrow().network.as_ref().is_some_and(|network| {
                network
                    .borrow_mut()
                    .kick_player(player.referent(), message.as_deref())
            });
            if !kicked {
                crate::net::remove_player_for_kick(lua, &host, &player)?;
            }
            Ok(())
        })?,
    ));

    methods.push((
        ("Player", "DistanceFromCharacter"),
        lua.create_function(|_, (this, point): (AnyUserData, Value)| {
            let (player, host) = receiver(&this, "Player", "DistanceFromCharacter")?;
            let point = vector_argument(&point, "DistanceFromCharacter", 1)?;
            let Some(character) = character(&host, &player) else {
                return Ok(0.0_f32);
            };
            let Some(position) = head_position(&character) else {
                return Ok(0.0_f32);
            };
            let delta = point - position;
            Ok((delta.x * delta.x + delta.y * delta.y + delta.z * delta.z).sqrt())
        })?,
    ));

    methods.push((
        ("Player", "GetCameraState"),
        lua.create_function(|lua, this: AnyUserData| {
            let (player, host) = receiver(&this, "Player", "GetCameraState")?;
            if host.borrow().kind == crate::ScriptContextKind::Client
                && local_player(&host) != Some(player.referent())
            {
                return Err(mlua::Error::RuntimeError(
                    "Player:GetCameraState can only be called on the local player from a \
                     LocalScript"
                        .to_owned(),
                ));
            }
            let camera = current_camera(&host).ok_or_else(|| {
                mlua::Error::RuntimeError(
                    "Player:GetCameraState: the workspace has no current camera".to_owned(),
                )
            })?;
            let table = lua.create_table()?;
            let cframe = match camera.get_property("CFrame") {
                Some(Variant::CFrame(cframe)) => cframe,
                _ => rbx_math::CFrame::IDENTITY,
            };
            table.set("CFrame", crate::datatypes::create_userdata(lua, cframe)?)?;
            let field_of_view = match camera.get_property("FieldOfView") {
                Some(Variant::Float32(value)) => value,
                Some(Variant::Float64(value)) => value as f32,
                _ => 70.0,
            };
            table.set("FieldOfView", field_of_view)?;
            let viewport = match camera.get_property("ViewportSize") {
                Some(Variant::Vector2(value)) => value,
                _ => rbx_math::Vector2::new(0.0, 0.0),
            };
            table.set(
                "ViewportSize",
                crate::datatypes::create_userdata(lua, viewport)?,
            )?;
            Ok(table)
        })?,
    ));

    methods.push((
        ("Player", "HasAppearanceLoaded"),
        lua.create_function(|_, this: AnyUserData| {
            let (player, _) = receiver(&this, "Player", "HasAppearanceLoaded")?;
            Ok(bool_property(&player, "AppearanceDidLoad")
                || bool_property(&player, "InternalCharacterAppearanceLoaded"))
        })?,
    ));

    methods.push((
        ("Player", "ClearCachedAvatarAppearance"),
        lua.create_function(|_, this: AnyUserData| {
            // The script host keeps no avatar-appearance cache; the engine's
            // character pipeline fetches the appearance at each load.
            receiver(&this, "Player", "ClearCachedAvatarAppearance")?;
            Ok(())
        })?,
    ));

    methods.push((
        ("Player", "LoadCharacterAppearance"),
        lua.create_function(|lua, (this, asset): (AnyUserData, Value)| {
            let (player, host) = receiver(&this, "Player", "LoadCharacterAppearance")?;
            let asset = instance_argument(&asset, "LoadCharacterAppearance", 1)?;
            let Some(character) = character(&host, &player) else {
                return Ok(());
            };
            let class = asset.class_name();
            let metadata = host.borrow().metadata.clone();
            let is = |name: &str| class == name || metadata.inherits(class, name);
            if is("Accessory")
                || is("Shirt")
                || is("ShirtGraphic")
                || is("CharacterMesh")
                || is("BodyColors")
                || is("Accoutrement")
            {
                asset
                    .set_parent(Some(&character))
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
            } else if is("Decal")
                || is("FileMesh")
                || is("SpecialMesh")
                || is("BlockMesh")
                || is("CylinderMesh")
                || is("Texture")
            {
                if let Some(head) = character.find_first_child("Head", false) {
                    asset
                        .set_parent(Some(&head))
                        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                }
            } else if is("Tool")
                && let Some(starter_gear) = player.find_first_child("StarterGear", false)
            {
                asset
                    .set_parent(Some(&starter_gear))
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
            }
            flush(lua, &host)?;
            Ok(())
        })?,
    ));

    methods.push((
        ("Player", "ClearCharacterAppearance"),
        lua.create_function(|lua, this: AnyUserData| {
            let (player, host) = receiver(&this, "Player", "ClearCharacterAppearance")?;
            let Some(character) = character(&host, &player) else {
                return Ok(());
            };
            let metadata = host.borrow().metadata.clone();
            for child in character.children() {
                let class = child.class_name();
                let removable = [
                    "Accessory",
                    "Shirt",
                    "Pants",
                    "ShirtGraphic",
                    "CharacterMesh",
                    "BodyColors",
                ]
                .iter()
                .any(|name| class == *name || metadata.inherits(class, name));
                if removable {
                    let _ = child.destroy();
                }
            }
            for torso_name in ["Torso", "UpperTorso"] {
                let Some(torso) = character.find_first_child(torso_name, false) else {
                    continue;
                };
                for child in torso.children() {
                    if child.class_name() == "Decal" {
                        let name = child.name().to_ascii_lowercase();
                        if name.contains("shirt") || name.contains("t-shirt") {
                            let _ = child.destroy();
                        }
                    }
                }
            }
            flush(lua, &host)?;
            Ok(())
        })?,
    ));

    {
        let name = "LoadCharacterWithAvatarRulesAsync";
        methods.push((
            ("Player", name),
            lua.create_function(move |lua, (this, rules): (AnyUserData, Value)| {
                let (player, host) = receiver(&this, "Player", name)?;
                if host.borrow().kind == crate::ScriptContextKind::Client {
                    return Err(mlua::Error::RuntimeError(
                        "LoadCharacterWithAvatarRulesAsync is only available on the server"
                            .to_owned(),
                    ));
                }
                validate_avatar_rules(&rules, name)?;
                load_character(lua, &host, &player)?;
                Ok(())
            })?,
        ));
    }

    methods.push((
        ("Player", "RequestStreamAroundAsync"),
        lua.create_function(
            |_, (this, position, timeout): (AnyUserData, Value, Option<Value>)| {
                let (_, host) = receiver(&this, "Player", "RequestStreamAroundAsync")?;
                vector_argument(&position, "RequestStreamAroundAsync", 1)?;
                if let Some(timeout) = timeout {
                    let Seconds(timeout) =
                        number_argument(&timeout, "RequestStreamAroundAsync", 2)?;
                    if timeout < 0.0 {
                        return Err(mlua::Error::RuntimeError(
                            "invalid argument #2 to 'RequestStreamAroundAsync' (timeout must be \
                             non-negative)"
                                .to_owned(),
                        ));
                    }
                }
                // The local engine replicates the whole tree, so every region
                // around the position is already present.
                let _ = host;
                Ok(())
            },
        )?,
    ));

    for name in ["AddReplicationFocus", "RemoveReplicationFocus"] {
        methods.push((
            ("Player", name),
            lua.create_function(move |_, (this, part): (AnyUserData, Value)| {
                let (player, host) = receiver(&this, "Player", name)?;
                let part = instance_argument(&part, name, 1)?;
                if !part.is_a("BasePart") {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to '{name}' (BasePart expected, got {})",
                        part.class_name()
                    )));
                }
                if host.borrow().kind == crate::ScriptContextKind::Client {
                    // The reference documents the call as having no effect in
                    // a LocalScript.
                    return Ok(());
                }
                let mut state = host.borrow_mut();
                let foci = state
                    .service_host
                    .replication_foci
                    .entry(player.referent())
                    .or_default();
                if name == "AddReplicationFocus" {
                    if !foci.contains(&part.referent()) {
                        foci.push(part.referent());
                    }
                } else {
                    foci.retain(|focus| *focus != part.referent());
                }
                Ok(())
            })?,
        ));
    }

    methods.push((
        ("Player", "PromptAgeCheck"),
        lua.create_function(|lua, this: AnyUserData| {
            let (player, host) = receiver(&this, "Player", "PromptAgeCheck")?;
            if host.borrow().kind == crate::ScriptContextKind::Client
                && local_player(&host) != Some(player.referent())
            {
                return Err(mlua::Error::RuntimeError(
                    "PromptAgeCheck can only target the local player from a LocalScript".to_owned(),
                ));
            }
            // Repeated calls inside the cooldown window are silently ignored.
            let now = host.borrow().time;
            {
                let state = host.borrow();
                if state
                    .service_host
                    .age_check_prompts
                    .get(&player.referent())
                    .is_some_and(|last| now - *last < 5.0)
                {
                    return Ok(());
                }
            }
            host.borrow_mut()
                .service_host
                .age_check_prompts
                .insert(player.referent(), now);
            let data_model = host.borrow().data_model.clone();
            let Some(players) = data_model.find_service("Players").ok().flatten() else {
                return Ok(());
            };
            crate::signal_api::fire_named(
                lua,
                &host,
                players.referent(),
                "PromptAgeCheckRequested",
                vec![Value::UserData(instance_api::instance_value(
                    lua, &host, &player,
                )?)],
            )?;
            Ok(())
        })?,
    ));

    // The legacy player data pair keeps the documented in-memory semantics:
    // missing boolean, number and string keys answer false, 0 and "".
    methods.push((
        ("Player", "SaveBoolean"),
        lua.create_function(|_, (this, key, value): (AnyUserData, String, bool)| {
            let (player, host) = receiver(&this, "Player", "SaveBoolean")?;
            host.borrow_mut()
                .service_host
                .player_values
                .insert((player.referent(), key), Variant::Bool(value));
            Ok(())
        })?,
    ));
    methods.push((
        ("Player", "SaveNumber"),
        lua.create_function(|_, (this, key, value): (AnyUserData, String, f64)| {
            let (player, host) = receiver(&this, "Player", "SaveNumber")?;
            host.borrow_mut()
                .service_host
                .player_values
                .insert((player.referent(), key), Variant::Float64(value));
            Ok(())
        })?,
    ));
    methods.push((
        ("Player", "SaveString"),
        lua.create_function(|_, (this, key, value): (AnyUserData, String, String)| {
            let (player, host) = receiver(&this, "Player", "SaveString")?;
            host.borrow_mut()
                .service_host
                .player_values
                .insert((player.referent(), key), Variant::String(value));
            Ok(())
        })?,
    ));
    methods.push((
        ("Player", "SaveInstance"),
        lua.create_function(|_, (this, key, value): (AnyUserData, String, Value)| {
            let (player, host) = receiver(&this, "Player", "SaveInstance")?;
            let value = instance_argument(&value, "SaveInstance", 2)?;
            host.borrow_mut().service_host.player_values.insert(
                (player.referent(), key),
                Variant::Ref(Some(value.referent())),
            );
            Ok(())
        })?,
    ));
    methods.push((
        ("Player", "LoadBoolean"),
        lua.create_function(|_, (this, key): (AnyUserData, String)| {
            let (player, host) = receiver(&this, "Player", "LoadBoolean")?;
            let stored = host
                .borrow()
                .service_host
                .player_values
                .get(&(player.referent(), key))
                .cloned();
            Ok(matches!(stored, Some(Variant::Bool(true))))
        })?,
    ));
    methods.push((
        ("Player", "LoadNumber"),
        lua.create_function(|_, (this, key): (AnyUserData, String)| {
            let (player, host) = receiver(&this, "Player", "LoadNumber")?;
            let stored = host
                .borrow()
                .service_host
                .player_values
                .get(&(player.referent(), key))
                .cloned();
            let value = match stored {
                Some(Variant::Float64(value)) => value,
                Some(Variant::Float32(value)) => f64::from(value),
                Some(Variant::Int64(value)) => value as f64,
                Some(Variant::Int32(value)) => f64::from(value),
                _ => 0.0,
            };
            Ok(value)
        })?,
    ));
    methods.push((
        ("Player", "LoadString"),
        lua.create_function(|lua, (this, key): (AnyUserData, String)| {
            let (player, host) = receiver(&this, "Player", "LoadString")?;
            let stored = host
                .borrow()
                .service_host
                .player_values
                .get(&(player.referent(), key))
                .cloned();
            match stored {
                Some(Variant::String(value)) => Ok(Value::String(lua.create_string(&value)?)),
                _ => Ok(Value::String(lua.create_string("")?)),
            }
        })?,
    ));
    methods.push((
        ("Player", "LoadInstance"),
        lua.create_function(|lua, (this, key): (AnyUserData, String)| {
            let (player, host) = receiver(&this, "Player", "LoadInstance")?;
            let stored = host
                .borrow()
                .service_host
                .player_values
                .get(&(player.referent(), key))
                .cloned();
            let Some(Variant::Ref(Some(referent))) = stored else {
                return Ok(Value::Nil);
            };
            let Some(instance) = host.borrow().instance(referent) else {
                return Ok(Value::Nil);
            };
            Ok(Value::UserData(instance_api::instance_value(
                lua, &host, &instance,
            )?))
        })?,
    ));

    methods.push((
        ("Player", "WaitForDataReady"),
        lua.create_function(|_, this: AnyUserData| {
            // The saved values live in this process, so they are ready before
            // any script runs.
            receiver(&this, "Player", "WaitForDataReady")?;
            Ok(true)
        })?,
    ));

    // Friend and group queries read Roblox's social web APIs. No friend list,
    // rank or role is invented: each call validates its documented argument
    // and raises a typed failure naming the missing service.
    for name in [
        "GetFriendsInServerAsync",
        "GetFriendsInUniverseAsync",
        "GetFriendsWhoPlayedAsync",
    ] {
        methods.push((
            ("Player", name),
            lua.create_function(move |_, this: AnyUserData| {
                receiver(&this, "Player", name)?;
                Err::<(), _>(remote_error(
                    match name {
                        "GetFriendsInServerAsync" => "Player:GetFriendsInServerAsync",
                        "GetFriendsInUniverseAsync" => "Player:GetFriendsInUniverseAsync",
                        _ => "Player:GetFriendsWhoPlayedAsync",
                    },
                    "friends",
                ))
            })?,
        ));
    }
    for name in ["GetFriendsOnline", "GetFriendsOnlineAsync"] {
        methods.push((
            ("Player", name),
            lua.create_function(move |_, (this, max): (AnyUserData, Option<Value>)| {
                receiver(&this, "Player", name)?;
                if let Some(max) = max {
                    let max = integer_argument(&max, name, 1)?;
                    if max < 0 {
                        return Err(mlua::Error::RuntimeError(format!(
                            "invalid argument #1 to '{name}' (maxFriends must be non-negative)"
                        )));
                    }
                }
                Err::<(), _>(remote_error("Player:GetFriendsOnlineAsync", "friends"))
            })?,
        ));
    }
    for name in ["IsFriendsWith", "IsFriendsWithAsync"] {
        methods.push((
            ("Player", name),
            lua.create_function(move |_, (this, id): (AnyUserData, Value)| {
                receiver(&this, "Player", name)?;
                integer_argument(&id, name, 1)?;
                Err::<(), _>(remote_error("Player:IsFriendsWithAsync", "friends"))
            })?,
        ));
    }
    methods.push((
        ("Player", "IsBestFriendsWith"),
        lua.create_function(|_, (this, id): (AnyUserData, Value)| {
            receiver(&this, "Player", "IsBestFriendsWith")?;
            integer_argument(&id, "IsBestFriendsWith", 1)?;
            // The "best friends" feature was removed; the reference answers
            // false for every user.
            Ok(false)
        })?,
    ));
    for name in ["IsInGroup", "IsInGroupAsync"] {
        methods.push((
            ("Player", name),
            lua.create_function(move |_, (this, group): (AnyUserData, Value)| {
                receiver(&this, "Player", name)?;
                integer_argument(&group, name, 1)?;
                Err::<(), _>(remote_error("Player:IsInGroupAsync", "groups"))
            })?,
        ));
    }
    for name in ["GetRankInGroup", "GetRankInGroupAsync"] {
        methods.push((
            ("Player", name),
            lua.create_function(move |_, (this, group): (AnyUserData, Value)| {
                receiver(&this, "Player", name)?;
                integer_argument(&group, name, 1)?;
                Err::<(), _>(remote_error("Player:GetRankInGroupAsync", "groups"))
            })?,
        ));
    }
    for name in ["GetRoleInGroup", "GetRoleInGroupAsync"] {
        methods.push((
            ("Player", name),
            lua.create_function(move |_, (this, group): (AnyUserData, Value)| {
                receiver(&this, "Player", name)?;
                integer_argument(&group, name, 1)?;
                Err::<(), _>(remote_error("Player:GetRoleInGroupAsync", "groups"))
            })?,
        ));
    }

    // `Players` user lookups answer locally for connected users and fail with
    // a typed error for everyone else.
    methods.push((
        ("Players", "GetNameFromUserIdAsync"),
        lua.create_function(|_, (this, id): (AnyUserData, Value)| {
            let (_, host) = receiver(&this, "Players", "GetNameFromUserIdAsync")?;
            let id = integer_argument(&id, "GetNameFromUserIdAsync", 1)?;
            if let Some(player) = player_by_user_id(&host, id) {
                return Ok(player.name());
            }
            Err(remote_error("Players:GetNameFromUserIdAsync", "users"))
        })?,
    ));
    methods.push((
        ("Players", "GetUserIdFromNameAsync"),
        lua.create_function(|_, (this, name): (AnyUserData, String)| {
            let (_, host) = receiver(&this, "Players", "GetUserIdFromNameAsync")?;
            if let Some(player) = player_by_name(&host, &name)
                && let Some(id) = user_id(&player)
            {
                return Ok(id);
            }
            Err(remote_error("Players:GetUserIdFromNameAsync", "users"))
        })?,
    ));
    methods.push((
        ("Players", "GetProfileConfigurationFromUserIdAsync"),
        lua.create_function(|_, (this, id): (AnyUserData, Value)| {
            receiver(&this, "Players", "GetProfileConfigurationFromUserIdAsync")?;
            integer_argument(&id, "GetProfileConfigurationFromUserIdAsync", 1)?;
            Err::<(), _>(remote_error(
                "Players:GetProfileConfigurationFromUserIdAsync",
                "users",
            ))
        })?,
    ));
    methods.push((
        ("Players", "GetCharacterAppearanceAsync"),
        lua.create_function(|_, (this, id): (AnyUserData, Value)| {
            receiver(&this, "Players", "GetCharacterAppearanceAsync")?;
            integer_argument(&id, "GetCharacterAppearanceAsync", 1)?;
            Err::<(), _>(remote_error(
                "Players:GetCharacterAppearanceAsync",
                "avatar",
            ))
        })?,
    ));
    methods.push((
        ("Players", "GetFriendsAsync"),
        lua.create_function(|_, (this, id): (AnyUserData, Value)| {
            receiver(&this, "Players", "GetFriendsAsync")?;
            integer_argument(&id, "GetFriendsAsync", 1)?;
            Err::<(), _>(remote_error("Players:GetFriendsAsync", "friends"))
        })?,
    ));
    for name in [
        "GetHumanoidDescriptionFromOutfitId",
        "GetHumanoidDescriptionFromOutfitIdAsync",
    ] {
        methods.push((
            ("Players", name),
            lua.create_function(move |_, (this, id): (AnyUserData, i64)| {
                receiver(&this, "Players", name)?;
                if id < 0 {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to '{name}' (outfit id must be positive)"
                    )));
                }
                Err::<(), _>(remote_error(
                    "Players:GetHumanoidDescriptionFromOutfitIdAsync",
                    "avatar outfit",
                ))
            })?,
        ));
    }
    methods.push((
        ("Players", "GetBanHistoryAsync"),
        lua.create_function(|_, (this, id): (AnyUserData, Value)| {
            receiver(&this, "Players", "GetBanHistoryAsync")?;
            integer_argument(&id, "GetBanHistoryAsync", 1)?;
            Err::<(), _>(remote_error("Players:GetBanHistoryAsync", "ban"))
        })?,
    ));
    methods.push((
        ("Players", "BanAsync"),
        lua.create_function(|_, (this, config): (AnyUserData, Value)| {
            receiver(&this, "Players", "BanAsync")?;
            ban_config(&config, true)?;
            Err::<(), _>(remote_error("Players:BanAsync", "ban"))
        })?,
    ));
    methods.push((
        ("Players", "UnbanAsync"),
        lua.create_function(|_, (this, config): (AnyUserData, Value)| {
            receiver(&this, "Players", "UnbanAsync")?;
            ban_config(&config, false)?;
            Err::<(), _>(remote_error("Players:UnbanAsync", "ban"))
        })?,
    ));

    // `StarterPlayer` layered-clothing configuration.
    methods.push((
        ("StarterPlayer", "GetLoadCharacterLayeredClothing"),
        lua.create_function(|lua, this: AnyUserData| {
            let (starter, host) =
                receiver(&this, "StarterPlayer", "GetLoadCharacterLayeredClothing")?;
            // The property is `Hidden`, so only the load-mode getter sees the
            // stored value.
            let value = match starter.get_property_for_load("LoadCharacterLayeredClothing") {
                Some(Variant::Enum(EnumValue(value))) => value,
                _ => 0,
            };
            crate::api::enum_value_for(lua, &host, "LoadCharacterLayeredClothing", value)
        })?,
    ));
    methods.push((
        ("StarterPlayer", "SetLoadCharacterLayeredClothing"),
        lua.create_function(|lua, (this, mode): (AnyUserData, Value)| {
            let (starter, host) =
                receiver(&this, "StarterPlayer", "SetLoadCharacterLayeredClothing")?;
            let (_, value) = enum_argument(
                &mode,
                "LoadCharacterLayeredClothing",
                "SetLoadCharacterLayeredClothing",
                1,
            )?;
            // The property is `NotScriptable`; the method is its scriptable
            // surface, so the write takes the load path.
            starter
                .load_property(
                    "LoadCharacterLayeredClothing",
                    Variant::Enum(EnumValue(value)),
                )
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
            flush(lua, &host)?;
            Ok(())
        })?,
    ));

    let mut state = host.borrow_mut();
    for ((class, name), function) in methods {
        let function = crate::services_api::error_guard(lua, function)?;
        state
            .functions
            .service_methods
            .insert((class.to_owned(), name.to_owned()), function);
    }
    Ok(())
}

/// The receiver and host of a method call.
fn receiver(
    this: &AnyUserData,
    class: &str,
    member: &str,
) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects a {class}")))?;
    if data.instance.class_name() != class {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a {class} method"
        )));
    }
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

/// A typed failure for a member whose Roblox web service is absent.
fn remote_error(member: &str, service: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "{member} requires the Roblox {service} service, which this client does not have"
    ))
}

/// Reads a number argument as an integer.
fn integer_argument(value: &Value, member: &str, position: usize) -> mlua::Result<i64> {
    match value {
        Value::Integer(value) => Ok(*value),
        Value::Number(value)
            if value.is_finite()
                && value.fract() == 0.0
                && *value >= i64::MIN as f64
                && *value <= i64::MAX as f64 =>
        {
            Ok(*value as i64)
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (number expected, got {})",
            other.type_name()
        ))),
    }
}

/// A whole number read from a value.
struct Seconds(f64);

/// Reads a finite number argument.
fn number_argument(value: &Value, member: &str, position: usize) -> mlua::Result<Seconds> {
    match value {
        Value::Integer(value) => Ok(Seconds(*value as f64)),
        Value::Number(value) if value.is_finite() => Ok(Seconds(*value)),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (number expected, got {})",
            other.type_name()
        ))),
    }
}

/// Reads a string argument.
fn string_argument(value: &Value, member: &str, position: usize) -> mlua::Result<String> {
    match value {
        Value::String(text) => Ok(text.to_str()?.to_string()),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (string expected, got {})",
            other.type_name()
        ))),
    }
}

/// Reads an instance argument.
fn instance_argument(value: &Value, member: &str, position: usize) -> mlua::Result<Instance> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Instance expected, got {})",
            value.type_name()
        )));
    };
    let data = userdata.borrow::<InstanceData>().map_err(|_| {
        mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Instance expected)"
        ))
    })?;
    Ok(data.instance.clone())
}

/// Reads a `Vector3` argument.
fn vector_argument(value: &Value, member: &str, position: usize) -> mlua::Result<Vector3> {
    crate::datatypes::userdata::<Vector3>(value, "Vector3").map_err(|error| {
        mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' ({error})"
        ))
    })
}

/// Reads an enum item argument of `enum_name`.
fn enum_argument(
    value: &Value,
    enum_name: &str,
    member: &str,
    position: usize,
) -> mlua::Result<(String, u32)> {
    let invalid = || {
        mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Enum.{enum_name} expected)"
        ))
    };
    let Value::UserData(userdata) = value else {
        return Err(invalid());
    };
    let item = userdata
        .borrow::<crate::enum_api::EnumItemData>()
        .map_err(|_| invalid())?;
    if item.enum_name != enum_name {
        return Err(invalid());
    }
    Ok((item.item_name.clone(), item.value))
}

/// The local player's referent, when the host has a client transport.
fn local_player(host: &Rc<RefCell<HostState>>) -> Option<Ref> {
    host.borrow()
        .network
        .as_ref()
        .and_then(|network| network.borrow().local_player())
}

/// The player's `UserId`.
fn user_id(player: &Instance) -> Option<i64> {
    match player.get_property("UserId") {
        Some(Variant::Int64(value)) => Some(value),
        Some(Variant::Int32(value)) => Some(i64::from(value)),
        _ => None,
    }
}

/// The player's current character.
fn character(host: &Rc<RefCell<HostState>>, player: &Instance) -> Option<Instance> {
    let referent = match player.get_property("Character") {
        Some(Variant::Ref(Some(referent))) => referent,
        _ => return None,
    };
    host.borrow().instance(referent)
}

/// The character's head position, used by `DistanceFromCharacter`.
fn head_position(character: &Instance) -> Option<Vector3> {
    let head = character
        .find_first_child("Head", false)
        .or_else(|| character.find_first_child("HumanoidRootPart", false))
        .or_else(|| character.find_first_child("PrimaryPart", false))?;
    match head.get_property("CFrame") {
        Some(Variant::CFrame(cframe)) => Some(cframe.position()),
        _ => match head.get_property("Position") {
            Some(Variant::Vector3(position)) => Some(position),
            _ => None,
        },
    }
}

/// Reads a boolean property, defaulting to false.
fn bool_property(instance: &Instance, name: &str) -> bool {
    matches!(instance.get_property(name), Some(Variant::Bool(true)))
}

/// The workspace's current camera.
fn current_camera(host: &Rc<RefCell<HostState>>) -> Option<Instance> {
    let workspace = host.borrow().workspace.clone()?;
    let referent = match workspace.get_property("CurrentCamera") {
        Some(Variant::Ref(Some(referent))) => referent,
        _ => return None,
    };
    host.borrow().instance(referent)
}

/// A player in the data model with `id`.
fn player_by_user_id(host: &Rc<RefCell<HostState>>, id: i64) -> Option<Instance> {
    host.borrow()
        .data_model
        .children()
        .into_iter()
        .find(|child| child.class_name() == "Player" && user_id(child) == Some(id))
}

/// A player in the data model named `name`.
fn player_by_name(host: &Rc<RefCell<HostState>>, name: &str) -> Option<Instance> {
    host.borrow()
        .data_model
        .children()
        .into_iter()
        .find(|child| child.class_name() == "Player" && child.name() == name)
}

/// Validates the documented ban-configuration table.
///
/// `BanAsync` requires `UserIds`, `Duration`, `DisplayReason` and
/// `PrivateReason`; `UnbanAsync` requires the same `UserIds` list without the
/// reasons. Optional switches must be booleans when present.
fn ban_config(value: &Value, ban: bool) -> mlua::Result<()> {
    let member = if ban { "BanAsync" } else { "UnbanAsync" };
    let Value::Table(config) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (BanConfigType expected, got {})",
            value.type_name()
        )));
    };
    let Value::Table(user_ids) = config.get::<Value>("UserIds")? else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (UserIds is required)"
        )));
    };
    let user_ids = user_ids
        .sequence_values::<Value>()
        .collect::<mlua::Result<Vec<_>>>()?;
    if user_ids.is_empty() {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (UserIds must not be empty)"
        )));
    }
    if user_ids.len() > 50 {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (UserIds holds at most 50 ids)"
        )));
    }
    for id in &user_ids {
        match id {
            Value::Integer(id) if *id > 0 => {}
            Value::Number(id) if id.is_finite() && id.fract() == 0.0 && *id > 0.0 => {}
            _ => {
                return Err(mlua::Error::RuntimeError(format!(
                    "invalid argument #1 to '{member}' (each UserIds entry must be a positive \
                     integer)"
                )));
            }
        }
    }
    if ban {
        match config.get::<Value>("Duration")? {
            Value::Integer(-1) => {}
            Value::Integer(value) if value > 0 => {}
            Value::Number(value) if value.is_finite() && value.fract() == 0.0 && value > 0.0 => {}
            _ => {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'BanAsync' (Duration must be -1 or a positive \
                     integer)"
                        .to_owned(),
                ));
            }
        }
        match config.get::<Value>("DisplayReason")? {
            Value::String(text) if text.to_str()?.chars().count() <= 400 => {}
            Value::String(_) => {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'BanAsync' (DisplayReason holds at most 400 \
                     characters)"
                        .to_owned(),
                ));
            }
            _ => {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'BanAsync' (DisplayReason is required)".to_owned(),
                ));
            }
        }
        match config.get::<Value>("PrivateReason")? {
            Value::String(text) if text.to_str()?.chars().count() <= 1_000 => {}
            Value::String(_) => {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'BanAsync' (PrivateReason holds at most 1000 \
                     characters)"
                        .to_owned(),
                ));
            }
            _ => {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #1 to 'BanAsync' (PrivateReason is required)".to_owned(),
                ));
            }
        }
    }
    for key in ["ApplyToUniverse", "ExcludeAltAccounts", "ApplyDeviceBlock"] {
        match config.get::<Value>(key)? {
            Value::Nil | Value::Boolean(_) => {}
            _ => {
                return Err(mlua::Error::RuntimeError(format!(
                    "invalid argument #1 to '{member}' ({key} must be a boolean)"
                )));
            }
        }
    }
    Ok(())
}

/// Validates a `LoadCharacterWithAvatarRulesAsync` rules argument.
fn validate_avatar_rules(value: &Value, member: &str) -> mlua::Result<()> {
    match value {
        Value::Table(_) => Ok(()),
        Value::UserData(userdata) => userdata
            .borrow::<InstanceData>()
            .map_err(|_| {
                mlua::Error::RuntimeError(format!(
                    "invalid argument #1 to '{member}' (AvatarRules expected, got {})",
                    value.type_name()
                ))
            })
            .and_then(|data| {
                if data.instance.is_a("AvatarRules") {
                    Ok(())
                } else {
                    Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to '{member}' (AvatarRules expected, got {})",
                        data.instance.class_name()
                    )))
                }
            }),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (AvatarRules expected, got {})",
            other.type_name()
        ))),
    }
}

/// Loads the player's character through the character service.
fn load_character(lua: &Lua, host: &Rc<RefCell<HostState>>, player: &Instance) -> mlua::Result<()> {
    let service = host.borrow().character.clone().ok_or_else(|| {
        mlua::Error::RuntimeError(crate::character::CharacterError::NoService.to_string())
    })?;
    let emissions = service
        .borrow_mut()
        .player_load_character(player.referent())
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    crate::character_api::fire_emissions(lua, host, &emissions).map_err(mlua::Error::from)
}
