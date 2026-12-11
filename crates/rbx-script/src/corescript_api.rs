//! Core-script engine members: flags, engine features and `AddCoreScriptLocal`.
//!
//! These members are `RobloxScriptSecurity` or `LocalUserSecurity` in the
//! reflected database. The host answers them only when the running thread is a
//! core script; a place script gets the same rejection the official client
//! gives it.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Value};
use rbx_dom::Instance;

use crate::error::ScriptError;
use crate::flags::FlagValue;
use crate::host::{HostState, is_a};
use crate::instance_api::InstanceData;

/// The security decision for one core-only member.
fn require_core(host: &Rc<RefCell<HostState>>, member: &str) -> Result<(), ScriptError> {
    if host.borrow().is_core_script_current() {
        Ok(())
    } else {
        Err(ScriptError::NotPermitted {
            class: "DataModel".to_owned(),
            member: member.to_owned(),
        })
    }
}

/// The wrapped Luau function for a core-script member of `instance`.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    match (class.as_str(), key) {
        ("DataModel", "DefineFastFlag") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, name, default): (AnyUserData, String, bool)| {
                require_core(&host, "DefineFastFlag")?;
                let value = host
                    .borrow_mut()
                    .flags
                    .define(name, FlagValue::Bool(default));
                match value {
                    FlagValue::Bool(value) => Ok(value),
                    _ => Ok(default),
                }
            })
            .ok()
        }
        ("DataModel", "GetFastFlag") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, name): (AnyUserData, String)| {
                require_core(&host, "GetFastFlag")?;
                Ok(get_flag(&host, &name).unwrap_or(false))
            })
            .ok()
        }
        ("DataModel", "DefineFastInt") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, name, default): (AnyUserData, String, f64)| {
                require_core(&host, "DefineFastInt")?;
                let default = if default.is_finite() {
                    default as i64
                } else {
                    0
                };
                let value = host
                    .borrow_mut()
                    .flags
                    .define(name, FlagValue::Int(default));
                match value {
                    FlagValue::Int(value) => Ok(value),
                    _ => Ok(default),
                }
            })
            .ok()
        }
        ("DataModel", "GetFastInt") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, name): (AnyUserData, String)| {
                require_core(&host, "GetFastInt")?;
                Ok(get_int(&host, &name).unwrap_or(0))
            })
            .ok()
        }
        ("DataModel", "DefineFastString") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |lua, (_, name, default): (AnyUserData, String, String)| {
                    require_core(&host, "DefineFastString")?;
                    let value = host
                        .borrow_mut()
                        .flags
                        .define(name, FlagValue::String(default.clone()));
                    match value {
                        FlagValue::String(value) => Ok(Value::String(lua.create_string(value)?)),
                        _ => Ok(Value::String(lua.create_string(default)?)),
                    }
                },
            )
            .ok()
        }
        ("DataModel", "GetFastString") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, name): (AnyUserData, String)| {
                require_core(&host, "GetFastString")?;
                match get_string(&host, &name) {
                    Some(value) => Ok(Value::String(lua.create_string(value)?)),
                    None => Ok(Value::String(lua.create_string("")?)),
                }
            })
            .ok()
        }
        ("DataModel", "SetFlagVersion") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, _version): (AnyUserData, Value)| {
                require_core(&host, "SetFlagVersion")?;
                Ok(())
            })
            .ok()
        }
        ("DataModel", "GetEngineFeature") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, name): (AnyUserData, String)| {
                require_core(&host, "GetEngineFeature")?;
                Ok(host.borrow().flags.engine_feature(&name))
            })
            .ok()
        }
        ("AppStorageService" | "LocalStorageService", "GetItem") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, key, default): (AnyUserData, String, Option<String>)| {
                    require_core(&host, "GetItem")?;
                    let state = host.borrow();
                    Ok(state.local_storage.get(&key).cloned().or(default))
                },
            )
            .ok()
        }
        ("AppStorageService" | "LocalStorageService", "SetItem") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, key, value): (AnyUserData, String, String)| {
                require_core(&host, "SetItem")?;
                host.borrow_mut().local_storage.insert(key, value);
                Ok(())
            })
            .ok()
        }
        ("AppStorageService" | "LocalStorageService", "Flush") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "Flush")?;
                Ok(())
            })
            .ok()
        }
        ("AppStorageService" | "LocalStorageService", "WhenLoaded") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "WhenLoaded")?;
                Ok(())
            })
            .ok()
        }
        ("LocalizationTable", "SetEntries") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (this, entries): (AnyUserData, Value)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let entries = localization_entries(&entries)?;
                host.borrow_mut()
                    .localization_tables
                    .insert(instance.referent(), entries);
                Ok(())
            })
            .ok()
        }
        ("LocalizationTable", "GetEntries") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, this: AnyUserData| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let entries = host
                    .borrow()
                    .localization_tables
                    .get(&instance.referent())
                    .cloned()
                    .unwrap_or_default();
                let array = lua.create_table()?;
                for (index, entry) in entries.into_iter().enumerate() {
                    let item = lua.create_table()?;
                    item.set("Key", entry.key)?;
                    item.set("Source", entry.source)?;
                    if let Some(context) = entry.context {
                        item.set("Context", context)?;
                    }
                    array.raw_set(index + 1, item)?;
                }
                Ok(array)
            })
            .ok()
        }
        ("LocalizationTable", "GetTranslator") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (this, locale): (AnyUserData, String)| {
                let instance = this.borrow::<InstanceData>()?.instance.clone();
                let entries = host
                    .borrow()
                    .localization_tables
                    .get(&instance.referent())
                    .cloned()
                    .unwrap_or_default();
                translator_table(lua, &locale, entries)
            })
            .ok()
        }
        ("LocalizationService", "GetTranslatorForLocale") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, locale): (AnyUserData, String)| {
                let entries = all_localization_entries(&host);
                translator_table(lua, &locale, entries)
            })
            .ok()
        }
        ("LocalizationService", "GetTranslatorForPlayer") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, _player): (AnyUserData, Value)| {
                let entries = all_localization_entries(&host);
                translator_table(lua, "en-us", entries)
            })
            .ok()
        }
        ("StarterGui", "RegisterGetCore") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, name, callback): (AnyUserData, String, Function)| {
                    require_core(&host, "RegisterGetCore")?;
                    host.borrow_mut().get_core_callbacks.insert(name, callback);
                    Ok(())
                },
            )
            .ok()
        }
        ("StarterGui", "RegisterSetCore") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, name, callback): (AnyUserData, String, Function)| {
                    require_core(&host, "RegisterSetCore")?;
                    host.borrow_mut().set_core_callbacks.insert(name, callback);
                    Ok(())
                },
            )
            .ok()
        }
        ("StyleRule", "SetProperties")
        | ("StyleRule", "SetAttributes")
        | ("StyleRule", "SetSelectors")
        | ("StyleRule", "SetProperty")
        | ("StyleSheet", "SetRules")
        | ("StyleLink", "SetStyleSheet") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(())
            })
            .ok()
        }
        ("StyleRule", "GetProperties") | ("StyleRule", "GetAttributes") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("Teams", "GetTeams") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetTeams")?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("Teams", "GetTeam") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: (AnyUserData, Value)| {
                require_core(&host, "GetTeam")?;
                Ok(Value::Nil)
            })
            .ok()
        }
        ("PlayerScripts", "GetRegisteredComputerCameraMovementModes")
        | ("PlayerScripts", "GetRegisteredTouchCameraMovementModes")
        | ("PlayerScripts", "GetRegisteredComputerMovementModes")
        | ("PlayerScripts", "GetRegisteredTouchMovementModes") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, &member)?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("PlayerScripts", "RegisterComputerCameraMovementMode")
        | ("PlayerScripts", "RegisterTouchCameraMovementMode")
        | ("PlayerScripts", "RegisterComputerMovementMode")
        | ("PlayerScripts", "RegisterTouchMovementMode") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(())
            })
            .ok()
        }
        ("RunService", "GetRobloxVersion") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetRobloxVersion")?;
                let version = host
                    .borrow()
                    .metadata
                    .version()
                    .unwrap_or_else(|| "0.0.0".to_owned());
                Ok(Value::String(lua.create_string(version)?))
            })
            .ok()
        }
        ("RunService", "GetCoreScriptVersion") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetCoreScriptVersion")?;
                let version = host
                    .borrow()
                    .metadata
                    .version()
                    .unwrap_or_else(|| "0.0.0".to_owned());
                Ok(Value::String(lua.create_string(version)?))
            })
            .ok()
        }
        ("RunService", "GetRobloxClientChannel") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetRobloxClientChannel")?;
                Ok(Value::String(lua.create_string("production")?))
            })
            .ok()
        }
        ("RunService", "GetRobloxArchitecture") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetRobloxArchitecture")?;
                Ok(Value::String(lua.create_string("x64")?))
            })
            .ok()
        }
        ("RunService", "GetTotalScriptPlusExecutionTime") | ("RunService", "GetPhysicsStepId") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, &member)?;
                Ok(0i64)
            })
            .ok()
        }
        ("RunService", "GetRobloxGuiFocused") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "GetRobloxGuiFocused")?;
                Ok(host.borrow().gui_focused)
            })
            .ok()
        }
        ("RunService", "SetRobloxGuiFocused") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, focused): (AnyUserData, bool)| {
                require_core(&host, "SetRobloxGuiFocused")?;
                host.borrow_mut().gui_focused = focused;
                Ok(())
            })
            .ok()
        }
        ("RunService", "GetRobloxClientIxpEnrolledExperiments")
        | ("RunService", "GetControlAndVariantRolloutFlags") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetRobloxClientIxpEnrolledExperiments")?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("CaptureService", "RetrieveCaptures") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "RetrieveCaptures")?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("CaptureService", "IsCapturing") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsCapturing")?;
                Ok(false)
            })
            .ok()
        }
        ("TextService", "GetTextSize") => {
            let host = Rc::clone(host);
            lua
                .create_function(
                    move |lua,
                          (_, text, size, _font, frame): (
                        AnyUserData,
                        String,
                        f64,
                        Value,
                        Value,
                    )| {
                        require_core(&host, "GetTextSize")?;
                        let frame = match &frame {
                            Value::UserData(userdata)
                                if userdata
                                    .is::<crate::datatypes::LuaType<rbx_math::Vector2>>() =>
                            {
                                userdata
                                    .borrow::<crate::datatypes::LuaType<rbx_math::Vector2>>()?
                                    .0
                            }
                            _ => rbx_math::Vector2::new(0.0, 0.0),
                        };
                        let (text_size, line_height) = measure_text(&text, size as f32, frame);
                        Ok((
                            Value::UserData(crate::datatypes::create_userdata(lua, text_size)?),
                            Value::UserData(crate::datatypes::create_userdata(lua, line_height)?),
                        ))
                    },
                )
                .ok()
        }
        ("TextService", "GetTextBoundsAsync") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, params): (AnyUserData, mlua::Table)| {
                require_core(&host, "GetTextBoundsAsync")?;
                let text: String = params.get("Text").unwrap_or_default();
                let size: f64 = params.get("TextSize").unwrap_or(14.0);
                let frame: rbx_math::Vector2 = match params.get::<mlua::Value>("FrameSize")? {
                    Value::UserData(userdata) => userdata
                        .borrow::<crate::datatypes::LuaType<rbx_math::Vector2>>()
                        .map(|value| value.0)
                        .unwrap_or_default(),
                    _ => rbx_math::Vector2::new(0.0, 0.0),
                };
                let (text_size, line_height) = measure_text(&text, size as f32, frame);
                let table = lua.create_table()?;
                table.set(
                    "TextBounds",
                    crate::datatypes::create_userdata(lua, text_size)?,
                )?;
                table.set(
                    "TextPosition",
                    crate::datatypes::create_userdata(lua, rbx_math::Vector2::new(0.0, 0.0))?,
                )?;
                table.set(
                    "LineHeight",
                    crate::datatypes::create_userdata(lua, line_height)?,
                )?;
                table.set("TextFits", frame.x <= 0.0 || text_size.x <= frame.x)?;
                Ok(table)
            })
            .ok()
        }
        ("Player", "GetUnder13") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "GetUnder13")?;
                Ok(false)
            })
            .ok()
        }
        ("AdService", "GetAdTeleportInfo") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "GetAdTeleportInfo")?;
                Ok((0i64, 0i64))
            })
            .ok()
        }
        ("AdService", "IsAdLoaded") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsAdLoaded")?;
                Ok(false)
            })
            .ok()
        }
        ("AdService", "GetInterstitialAdStatus") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetInterstitialAdStatus")?;
                Ok(Value::String(lua.create_string("Unavailable")?))
            })
            .ok()
        }
        ("AdService", "GetAdAvailabilityNowAsync")
        | ("AdService", "GetAdAvailabilityNowForUniverseAsync")
        | ("AdService", "GetCampaignEligibilityAsync")
        | ("AdService", "GetUniversalAppAdsEligibility")
        | ("AdService", "GetReportAdInfo") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("RbxAnalyticsService", "GetPlaySessionId") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetPlaySessionId")?;
                let id = format!("rustblox-{:010x}", (host.borrow().time * 1000.0) as u64);
                Ok(Value::String(lua.create_string(id)?))
            })
            .ok()
        }
        ("RbxAnalyticsService", "GetSessionId") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, _: AnyUserData| {
                require_core(&host, "GetSessionId")?;
                Ok(Value::String(lua.create_string("rustblox-session")?))
            })
            .ok()
        }
        ("RbxAnalyticsService", "ReportCounter")
        | ("RbxAnalyticsService", "ReportStats")
        | ("RbxAnalyticsService", "ReportEvent")
        | ("RbxAnalyticsService", "SetRBXEvent")
        | ("RbxAnalyticsService", "SendEventDeferred")
        | ("RbxAnalyticsService", "SendEventImmediately")
        | ("RbxAnalyticsService", "SetRBXEventStream") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(())
            })
            .ok()
        }
        ("InsertService", "LoadLocalAsset") | ("InsertService", "LoadAsset") => {
            let host = Rc::clone(host);
            lua.create_function(move |lua, (_, path): (AnyUserData, Value)| {
                require_core(&host, "LoadLocalAsset")?;
                let name = match &path {
                    Value::String(text) => text
                        .to_str()
                        .ok()
                        .and_then(|text| {
                            text.rsplit('/')
                                .next()
                                .map(|name| name.trim_end_matches(".rbxm").to_owned())
                        })
                        .unwrap_or_else(|| "Asset".to_owned()),
                    _ => "Asset".to_owned(),
                };
                let dom = Rc::clone(&host.borrow().dom);
                let model = dom
                    .new_instance_with_parent("Model", None)
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                model
                    .set_name(&name)
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
                Ok(Value::UserData(crate::instance_api::instance_value(
                    lua, &host, &model,
                )?))
            })
            .ok()
        }
        ("DataModel", "IsLoaded") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsLoaded")?;
                Ok(true)
            })
            .ok()
        }
        ("ThirdPartyUserService", "IsSingleSignOnSupported") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsSingleSignOnSupported")?;
                Ok(false)
            })
            .ok()
        }
        ("VRService", "IsVRAppBuild") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsVRAppBuild")?;
                Ok(false)
            })
            .ok()
        }
        ("FaceAnimatorService", "IsStarted") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, _: AnyUserData| {
                require_core(&host, "IsStarted")?;
                Ok(false)
            })
            .ok()
        }
        ("MemStorageService", "GetItem") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, key): (AnyUserData, String)| {
                require_core(&host, "GetItem")?;
                Ok(host.borrow().mem_storage.get(&key).cloned())
            })
            .ok()
        }
        ("MemStorageService", "HasItem") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, key): (AnyUserData, String)| {
                require_core(&host, "HasItem")?;
                Ok(host.borrow().mem_storage.contains_key(&key))
            })
            .ok()
        }
        ("MemStorageService", "SetItem") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, key, value): (AnyUserData, String, String)| {
                require_core(&host, "SetItem")?;
                host.borrow_mut().mem_storage.insert(key, value);
                Ok(())
            })
            .ok()
        }
        ("MemStorageService", "RemoveItem") => {
            let host = Rc::clone(host);
            lua.create_function(move |_, (_, key): (AnyUserData, String)| {
                require_core(&host, "RemoveItem")?;
                host.borrow_mut().mem_storage.remove(&key);
                Ok(())
            })
            .ok()
        }
        ("MemStorageService", "Bind")
        | ("MemStorageService", "BindAndFire")
        | ("MemStorageService", "Call")
        | ("MemStorageService", "Fire") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                let connection = lua.create_table()?;
                connection.set("Disconnect", lua.create_function(|_, _: Value| Ok(()))?)?;
                Ok(Value::Table(connection))
            })
            .ok()
        }
        ("IXPService", "GetUserLayerLoadingStatus")
        | ("IXPService", "GetCreatorLayerLoadingStatus")
        | ("IXPService", "GetBrowserTrackerLayerLoadingStatus")
        | ("IXPService", "GetUserStatusForLayer")
        | ("IXPService", "GetCreatorStatusForLayer")
        | ("IXPService", "GetBrowserTrackerStatusForLayer") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                let item =
                    crate::enum_api::item_value(lua, &host, "IXPLoadingStatus", "Initialized")?;
                Ok(Value::UserData(item))
            })
            .ok()
        }
        ("IXPService", "GetUserLayerVariables")
        | ("IXPService", "GetCreatorLayerVariables")
        | ("IXPService", "GetBrowserTrackerLayerVariables") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("IXPService", "GetRegisteredUserLayersToStatus")
        | ("IXPService", "GetRegisteredCreatorLayersToStatus") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(Value::Table(lua.create_table()?))
            })
            .ok()
        }
        ("IXPService", "InitializeUserLayers")
        | ("IXPService", "InitializeCreatorLayers")
        | ("IXPService", "ClearUserLayers")
        | ("IXPService", "ClearCreatorLayers")
        | ("IXPService", "LogUserLayerExposure")
        | ("IXPService", "LogCreatorLayerExposure")
        | ("IXPService", "LogBrowserTrackerLayerExposure")
        | ("IXPService", "LogFlagLinkedLayerExposure") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(())
            })
            .ok()
        }
        ("MessageBusService", "Publish")
        | ("MessageBusService", "Fire")
        | ("MessageBusService", "SetRequestHandler")
        | ("MessageBusService", "PublishProtocolMethodRequest")
        | ("MessageBusService", "PublishProtocolMethodResponse") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(())
            })
            .ok()
        }
        ("MessageBusService", "Call")
        | ("MessageBusService", "MakeRequest")
        | ("MessageBusService", "GetLast") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |_, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                Ok(Value::Nil)
            })
            .ok()
        }
        ("MessageBusService", "Subscribe")
        | ("MessageBusService", "SubscribeToProtocolMethodRequest")
        | ("MessageBusService", "SubscribeToProtocolMethodResponse") => {
            let host = Rc::clone(host);
            let member = key.to_owned();
            lua.create_function(move |lua, _args: mlua::Variadic<Value>| {
                require_core(&host, &member)?;
                let connection = lua.create_table()?;
                connection.set("Disconnect", lua.create_function(|_, _: Value| Ok(()))?)?;
                Ok(Value::Table(connection))
            })
            .ok()
        }
        ("MessageBusService", "GetMessageId") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |_, (_, namespace, name): (AnyUserData, String, String)| {
                    require_core(&host, "GetMessageId")?;
                    Ok(format!("{namespace}.{name}"))
                },
            )
            .ok()
        }
        ("ScriptContext", "AddCoreScriptLocal") => {
            let host = Rc::clone(host);
            lua.create_function(
                move |lua, (this, name, parent): (AnyUserData, String, Value)| {
                    require_core(&host, "AddCoreScriptLocal")?;
                    let _ = this;
                    let parent = instance_argument(&parent, "AddCoreScriptLocal", 2)?;
                    let script =
                        crate::corescript::add_core_script_local(lua, &host, &name, &parent)?;
                    Ok(match script {
                        Some(script) => Value::UserData(crate::instance_api::instance_value(
                            lua, &host, &script,
                        )?),
                        None => Value::Nil,
                    })
                },
            )
            .ok()
        }
        _ => None,
    }
}

/// Host-computed members of core services.
pub(crate) fn property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let class = instance.class_name();
    let metadata = host.borrow().metadata.clone();
    if is_a(metadata.as_ref(), &class, "DataModel") && key == "IsSFFlagsLoaded" {
        if !host.borrow().is_core_script_current() {
            return Ok(None);
        }
        return Ok(Some(Value::Boolean(host.borrow().flags.loaded())));
    }
    if class == "DataModel" && matches!(key, "GameId" | "PlaceId") {
        return Ok(Some(Value::Integer(0)));
    }
    if class == "DataModel" && matches!(key, "JobId" | "PrivateServerId") {
        return Ok(Some(Value::String(lua.create_string("")?)));
    }
    if class == "ContentProvider" && key == "BaseUrl" {
        return Ok(Some(Value::String(
            lua.create_string("https://www.roblox.com")?,
        )));
    }
    if class == "LocalizationService" && matches!(key, "RobloxLocaleId" | "SystemLocaleId") {
        return Ok(Some(Value::String(lua.create_string("en-us")?)));
    }
    let _ = lua;
    Ok(None)
}

fn measure_text(
    text: &str,
    size: f32,
    frame: rbx_math::Vector2,
) -> (rbx_math::Vector2, rbx_math::Vector2) {
    let size = size.max(1.0);
    let mut lines = 0.0f32;
    let mut widest = 0.0f32;
    for line in text.split('\n') {
        lines += 1.0;
        let mut width = 0.0f32;
        for character in line.chars() {
            width += if character.is_whitespace() {
                size * 0.3
            } else if character.is_ascii_punctuation() {
                size * 0.35
            } else {
                size * 0.55
            };
        }
        if frame.x > 0.0 && width > frame.x {
            let wrapped = (width / frame.x).ceil().max(1.0);
            lines += wrapped - 1.0;
            width = frame.x;
        }
        widest = widest.max(width);
    }
    let height = lines.max(1.0) * size * 1.2;
    (
        rbx_math::Vector2::new(widest, height),
        rbx_math::Vector2::new(height, height),
    )
}

fn all_localization_entries(host: &Rc<RefCell<HostState>>) -> Vec<LocalizationEntry> {
    host.borrow()
        .localization_tables
        .values()
        .flatten()
        .cloned()
        .collect()
}

fn instance_argument(
    value: &Value,
    member: &'static str,
    position: usize,
) -> mlua::Result<Instance> {
    match value {
        Value::UserData(userdata) if userdata.is::<InstanceData>() => {
            Ok(userdata.borrow::<InstanceData>()?.instance.clone())
        }
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Instance expected, got {})",
            other.type_name()
        ))),
    }
}

fn get_flag(host: &Rc<RefCell<HostState>>, name: &str) -> Option<bool> {
    let mut state = host.borrow_mut();
    match state.flags.effective(name) {
        Some(FlagValue::Bool(value)) => Some(value),
        Some(_) => None,
        None => {
            if let Some(text) = state.flags.report_missing(name) {
                state.output.push(crate::OutputRecord {
                    kind: crate::OutputKind::Warn,
                    text,
                });
            }
            None
        }
    }
}

fn get_int(host: &Rc<RefCell<HostState>>, name: &str) -> Option<i64> {
    let mut state = host.borrow_mut();
    match state.flags.effective(name) {
        Some(FlagValue::Int(value)) => Some(value),
        Some(_) => None,
        None => {
            if let Some(text) = state.flags.report_missing(name) {
                state.output.push(crate::OutputRecord {
                    kind: crate::OutputKind::Warn,
                    text,
                });
            }
            None
        }
    }
}

fn get_string(host: &Rc<RefCell<HostState>>, name: &str) -> Option<String> {
    let mut state = host.borrow_mut();
    match state.flags.effective(name) {
        Some(FlagValue::String(value)) => Some(value),
        Some(_) => None,
        None => {
            if let Some(text) = state.flags.report_missing(name) {
                state.output.push(crate::OutputRecord {
                    kind: crate::OutputKind::Warn,
                    text,
                });
            }
            None
        }
    }
}

/// One `LocalizationTable` entry.
#[derive(Debug, Clone, Default)]
pub(crate) struct LocalizationEntry {
    pub(crate) key: String,
    pub(crate) source: String,
    pub(crate) context: Option<String>,
    pub(crate) values: std::collections::HashMap<String, String>,
}

/// A translator table's methods, backed by a snapshot of entries.
fn translator_table(
    lua: &Lua,
    locale: &str,
    entries: Vec<LocalizationEntry>,
) -> mlua::Result<mlua::Table> {
    let table = lua.create_table()?;
    table.set("LocaleId", locale)?;
    let format_entries = entries.clone();
    let format_locale = locale.to_owned();
    table.set(
        "FormatByKey",
        lua.create_function(
            move |lua, (_, key, args): (Value, String, Option<mlua::Table>)| {
                let _ = lua;
                let value = format_entry(&format_entries, &format_locale, &key, args.as_ref())?;
                Ok(value)
            },
        )?,
    )?;
    let translate_entries = entries;
    table.set(
        "Translate",
        lua.create_function(
            move |_, (_, key, context): (Value, String, Option<String>)| {
                let entry = translate_entries.iter().find(|entry| {
                    entry.key == key && (context.is_none() || entry.context == context)
                });
                Ok(entry.map(|entry| entry.source.clone()).unwrap_or_default())
            },
        )?,
    )?;
    Ok(table)
}

fn format_entry(
    entries: &[LocalizationEntry],
    locale: &str,
    key: &str,
    args: Option<&mlua::Table>,
) -> mlua::Result<String> {
    let Some(entry) = entries.iter().find(|entry| entry.key == key) else {
        return Ok(key.to_owned());
    };
    let mut text = entry
        .values
        .get(locale)
        .or_else(|| entry.values.get("en-us"))
        .cloned()
        .unwrap_or_else(|| entry.source.clone());
    if let Some(args) = args {
        for index in 1..=16 {
            let value: mlua::Value = args.raw_get(index)?;
            if matches!(value, mlua::Value::Nil) {
                continue;
            }
            let replacement = value.to_string()?;
            text = text.replace(&format!("{{{index}}}"), &replacement);
        }
    }
    Ok(text)
}

fn localization_entries(value: &Value) -> mlua::Result<Vec<LocalizationEntry>> {
    let Value::Table(array) = value else {
        return Err(mlua::Error::RuntimeError(
            "SetEntries expects a table".to_owned(),
        ));
    };
    let mut entries = Vec::new();
    for item in array.sequence_values::<mlua::Table>() {
        let item = item?;
        let entry = LocalizationEntry {
            key: item.get::<Option<String>>("Key")?.unwrap_or_default(),
            source: item.get::<Option<String>>("Source")?.unwrap_or_default(),
            context: item.get::<Option<String>>("Context")?,
            values: match item.get::<Option<mlua::Table>>("Values")? {
                Some(values) => {
                    let mut map = std::collections::HashMap::new();
                    for pair in values.pairs::<String, String>() {
                        let (locale, text) = pair?;
                        map.insert(locale, text);
                    }
                    map
                }
                None => std::collections::HashMap::new(),
            },
        };
        entries.push(entry);
    }
    Ok(entries)
}
