//! `GenerationService` and `AvatarCreationService` local surface.
//!
//! Both services are thin front ends over Roblox's Cube 3D generation and
//! avatar-generation web services
//! (`https://create.roblox.com/docs/reference/engine/classes/GenerationService`,
//! `.../AvatarCreationService`). This client has no such backend, so every
//! generation, upload, session, token and validation query validates its
//! documented argument types and limits first, then raises a typed failure
//! naming the missing service. Nothing is generated, purchased or uploaded.
//!
//! The two mock-selfie hooks are local by design: `SetMockSelfieInput`
//! records the supplied `EditableImage` and `ClearMockSelfieInput` drops it,
//! which is the state the real service reads when a generation request is
//! mocked. `GetValidationRules` and the `ValidateUGC*` members describe remote
//! rule data, so they fail rather than invent limits.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value};
use rbx_dom::Instance;

use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::InstanceData;

/// Installs the `GenerationService` and `AvatarCreationService` methods.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: Vec<((&'static str, &'static str), Function)> = Vec::new();

    // -- GenerationService -------------------------------------------------
    methods.push((
        ("GenerationService", "GetModelGenerationStatus"),
        lua.create_function(|_, (this, job): (AnyUserData, String)| {
            receiver(&this, "GenerationService", "GetModelGenerationStatus")?;
            let _ = job;
            Err::<(), _>(fail(
                "GenerationService:GetModelGenerationStatus",
                "generation",
            ))
        })?,
    ));
    methods.push(
        (
            ("GenerationService", "ConnectAsync"),
            lua.create_function(
                |_,
                 (this, session, sdp, kind, relay): (
                    AnyUserData,
                    String,
                    String,
                    String,
                    String,
                )| {
                    receiver(&this, "GenerationService", "ConnectAsync")?;
                    let _ = (session, sdp, kind, relay);
                    Err::<(), _>(fail(
                        "GenerationService:ConnectAsync",
                        "generation transport",
                    ))
                },
            )?,
        ),
    );
    methods.push((
        ("GenerationService", "DisconnectAsync"),
        lua.create_function(|_, (this, session): (AnyUserData, String)| {
            receiver(&this, "GenerationService", "DisconnectAsync")?;
            let _ = session;
            Err::<(), _>(fail(
                "GenerationService:DisconnectAsync",
                "generation transport",
            ))
        })?,
    ));
    methods.push((
        ("GenerationService", "GenerateMeshAsync"),
        lua.create_function(
            |_,
             (this, inputs, player, options, callback): (
                AnyUserData,
                Table,
                Value,
                Table,
                Option<Function>,
            )| {
                let (_, host) = receiver(&this, "GenerationService", "GenerateMeshAsync")?;
                require_server(&host, "GenerationService:GenerateMeshAsync")?;
                prompt_input(&inputs, "GenerateMeshAsync")?;
                player_argument(&player, "GenerateMeshAsync", 2)?;
                let _ = (options, callback);
                Err::<(), _>(fail("GenerationService:GenerateMeshAsync", "generation"))
            },
        )?,
    ));
    methods.push((
        ("GenerationService", "GenerateModelAsync"),
        lua.create_function(
            |_, (this, inputs, schema, options): (AnyUserData, Table, Table, Option<Table>)| {
                receiver(&this, "GenerationService", "GenerateModelAsync")?;
                prompt_input(&inputs, "GenerateModelAsync")?;
                let _ = (schema, options);
                Err::<(), _>(fail("GenerationService:GenerateModelAsync", "generation"))
            },
        )?,
    ));
    methods.push((
        ("GenerationService", "GetGenerationBalanceAsync"),
        lua.create_function(|_, this: AnyUserData| {
            receiver(&this, "GenerationService", "GetGenerationBalanceAsync")?;
            Err::<(), _>(fail(
                "GenerationService:GetGenerationBalanceAsync",
                "generation",
            ))
        })?,
    ));
    methods.push((
        ("GenerationService", "GetGenerationDetailsAsync"),
        lua.create_function(|_, (this, ids, input): (AnyUserData, Table, Table)| {
            receiver(&this, "GenerationService", "GetGenerationDetailsAsync")?;
            let _ = (ids, input);
            Err::<(), _>(fail(
                "GenerationService:GetGenerationDetailsAsync",
                "generation",
            ))
        })?,
    ));
    methods.push((
        ("GenerationService", "GetGenerationModelSchemaAsync"),
        lua.create_function(|_, (this, model): (AnyUserData, String)| {
            receiver(&this, "GenerationService", "GetGenerationModelSchemaAsync")?;
            let _ = model;
            Err::<(), _>(fail(
                "GenerationService:GetGenerationModelSchemaAsync",
                "generation",
            ))
        })?,
    ));
    methods.push((
        ("GenerationService", "GetVideoGenSessionAsync"),
        lua.create_function(|_, this: AnyUserData| {
            receiver(&this, "GenerationService", "GetVideoGenSessionAsync")?;
            Err::<(), _>(fail(
                "GenerationService:GetVideoGenSessionAsync",
                "generation",
            ))
        })?,
    ));
    methods.push((
        ("GenerationService", "GetVideoGenTriggersAsync"),
        lua.create_function(|_, (this, session, lookback): (AnyUserData, String, i64)| {
            receiver(&this, "GenerationService", "GetVideoGenTriggersAsync")?;
            if lookback < 0 {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #2 to 'GetVideoGenTriggersAsync' (lookbackSeconds must \
                         be non-negative)"
                        .to_owned(),
                ));
            }
            let _ = session;
            Err::<(), _>(fail(
                "GenerationService:GetVideoGenTriggersAsync",
                "generation",
            ))
        })?,
    ));
    methods.push((
        ("GenerationService", "ListGenerationModelsAsync"),
        lua.create_function(|_, (this, query): (AnyUserData, Table)| {
            receiver(&this, "GenerationService", "ListGenerationModelsAsync")?;
            let _ = query;
            Err::<(), _>(fail(
                "GenerationService:ListGenerationModelsAsync",
                "generation",
            ))
        })?,
    ));
    methods.push((
        ("GenerationService", "LoadGeneratedMeshAsync"),
        lua.create_function(|_, (this, id): (AnyUserData, String)| {
            receiver(&this, "GenerationService", "LoadGeneratedMeshAsync")?;
            let _ = id;
            Err::<(), _>(fail(
                "GenerationService:LoadGeneratedMeshAsync",
                "generation",
            ))
        })?,
    ));
    methods.push((
        ("GenerationService", "LoadModelGenerationResultAsync"),
        lua.create_function(|_, (this, job): (AnyUserData, String)| {
            receiver(&this, "GenerationService", "LoadModelGenerationResultAsync")?;
            let _ = job;
            Err::<(), _>(fail(
                "GenerationService:LoadModelGenerationResultAsync",
                "generation",
            ))
        })?,
    ));
    methods.push((
        ("GenerationService", "SegmentMeshAsync"),
        lua.create_function(
            |_, (this, mesh, schema, options): (AnyUserData, Value, Table, Option<Table>)| {
                receiver(&this, "GenerationService", "SegmentMeshAsync")?;
                mesh_part_argument(&mesh, "SegmentMeshAsync", 1)?;
                let _ = (schema, options);
                Err::<(), _>(fail("GenerationService:SegmentMeshAsync", "generation"))
            },
        )?,
    ));
    methods.push((
        ("GenerationService", "StartModelGenerationAsync"),
        lua.create_function(|_, (this, request): (AnyUserData, Table)| {
            receiver(&this, "GenerationService", "StartModelGenerationAsync")?;
            let _ = request;
            Err::<(), _>(fail(
                "GenerationService:StartModelGenerationAsync",
                "generation",
            ))
        })?,
    ));
    methods.push((
        ("GenerationService", "StartVideoGenSessionAsync"),
        lua.create_function(
            |_,
             (this, session, prompt, image, image_ref, triggers): (
                AnyUserData,
                String,
                String,
                String,
                String,
                Table,
            )| {
                receiver(&this, "GenerationService", "StartVideoGenSessionAsync")?;
                let _ = (session, prompt, image, image_ref, triggers);
                Err::<(), _>(fail(
                    "GenerationService:StartVideoGenSessionAsync",
                    "generation",
                ))
            },
        )?,
    ));
    methods.push((
        ("GenerationService", "UpdateVideoGenSessionPromptAsync"),
        lua.create_function(
            |_,
             (this, session, prompt, image, image_ref, mode): (
                AnyUserData,
                String,
                String,
                String,
                String,
                String,
            )| {
                receiver(
                    &this,
                    "GenerationService",
                    "UpdateVideoGenSessionPromptAsync",
                )?;
                let _ = (session, prompt, image, image_ref, mode);
                Err::<(), _>(fail(
                    "GenerationService:UpdateVideoGenSessionPromptAsync",
                    "generation",
                ))
            },
        )?,
    ));
    methods.push((
        ("GenerationService", "UpdateVideoGenSessionTriggersAsync"),
        lua.create_function(
            |_, (this, session, triggers): (AnyUserData, String, Table)| {
                receiver(
                    &this,
                    "GenerationService",
                    "UpdateVideoGenSessionTriggersAsync",
                )?;
                let _ = (session, triggers);
                Err::<(), _>(fail(
                    "GenerationService:UpdateVideoGenSessionTriggersAsync",
                    "generation",
                ))
            },
        )?,
    ));

    // -- AvatarCreationService --------------------------------------------
    methods.push((
        ("AvatarCreationService", "AutoSetupAvatarAsync"),
        lua.create_function(
            |_, (this, player, params, callback): (AnyUserData, Value, Table, Option<Function>)| {
                let (_, host) = receiver(&this, "AvatarCreationService", "AutoSetupAvatarAsync")?;
                require_server(&host, "AvatarCreationService:AutoSetupAvatarAsync")?;
                player_argument(&player, "AutoSetupAvatarAsync", 1)?;
                let _ = (params, callback);
                Err::<(), _>(fail(
                    "AvatarCreationService:AutoSetupAvatarAsync",
                    "avatar generation",
                ))
            },
        )?,
    ));
    methods.push((
        ("AvatarCreationService", "ClearMockSelfieInput"),
        lua.create_function(|_, this: AnyUserData| {
            let (_, host) = receiver(&this, "AvatarCreationService", "ClearMockSelfieInput")?;
            host.borrow_mut().service_host.mock_selfie = None;
            Ok(())
        })?,
    ));
    methods.push((
        ("AvatarCreationService", "SetMockSelfieInput"),
        lua.create_function(|_, (this, image): (AnyUserData, Value)| {
            let (_, host) = receiver(&this, "AvatarCreationService", "SetMockSelfieInput")?;
            let image = instance_argument(&image, "SetMockSelfieInput", 1)?;
            if !image.is_a("EditableImage") {
                return Err(mlua::Error::RuntimeError(format!(
                    "invalid argument #1 to 'SetMockSelfieInput' (EditableImage expected, got {})",
                    image.class_name()
                )));
            }
            host.borrow_mut().service_host.mock_selfie = Some(image.referent());
            Ok(())
        })?,
    ));
    methods.push((
        ("AvatarCreationService", "GenerateAvatar2DPreviewAsync"),
        lua.create_function(
            |_, (this, params, callback): (AnyUserData, Table, Option<Function>)| {
                let (_, host) = receiver(
                    &this,
                    "AvatarCreationService",
                    "GenerateAvatar2DPreviewAsync",
                )?;
                require_server(&host, "AvatarCreationService:GenerateAvatar2DPreviewAsync")?;
                required_string(&params, "SessionId", "GenerateAvatar2DPreviewAsync", 1)?;
                required_string(&params, "FileId", "GenerateAvatar2DPreviewAsync", 1)?;
                let _ = callback;
                Err::<(), _>(fail(
                    "AvatarCreationService:GenerateAvatar2DPreviewAsync",
                    "avatar generation",
                ))
            },
        )?,
    ));
    methods.push((
        ("AvatarCreationService", "GenerateAvatarAsync"),
        lua.create_function(
            |_, (this, params, callback): (AnyUserData, Table, Option<Function>)| {
                let (_, host) = receiver(&this, "AvatarCreationService", "GenerateAvatarAsync")?;
                require_server(&host, "AvatarCreationService:GenerateAvatarAsync")?;
                required_string(&params, "SessionId", "GenerateAvatarAsync", 1)?;
                required_string(&params, "PreviewId", "GenerateAvatarAsync", 1)?;
                let _ = callback;
                Err::<(), _>(fail(
                    "AvatarCreationService:GenerateAvatarAsync",
                    "avatar generation",
                ))
            },
        )?,
    ));
    methods.push((
        ("AvatarCreationService", "GetBatchTokenDetailsAsync"),
        lua.create_function(|_, (this, tokens): (AnyUserData, Table)| {
            receiver(&this, "AvatarCreationService", "GetBatchTokenDetailsAsync")?;
            let _ = tokens;
            Err::<(), _>(fail(
                "AvatarCreationService:GetBatchTokenDetailsAsync",
                "avatar creation token",
            ))
        })?,
    ));
    methods.push((
        ("AvatarCreationService", "GetValidationRules"),
        lua.create_function(|_, this: AnyUserData| {
            receiver(&this, "AvatarCreationService", "GetValidationRules")?;
            Err::<(), _>(fail(
                "AvatarCreationService:GetValidationRules",
                "avatar validation",
            ))
        })?,
    ));
    methods.push((
        ("AvatarCreationService", "LoadAvatar2DPreviewAsync"),
        lua.create_function(|_, (this, preview): (AnyUserData, String)| {
            receiver(&this, "AvatarCreationService", "LoadAvatar2DPreviewAsync")?;
            let _ = preview;
            Err::<(), _>(fail(
                "AvatarCreationService:LoadAvatar2DPreviewAsync",
                "avatar generation",
            ))
        })?,
    ));
    methods.push((
        ("AvatarCreationService", "LoadGeneratedAvatarAsync"),
        lua.create_function(|_, (this, generation): (AnyUserData, String)| {
            receiver(&this, "AvatarCreationService", "LoadGeneratedAvatarAsync")?;
            let _ = generation;
            Err::<(), _>(fail(
                "AvatarCreationService:LoadGeneratedAvatarAsync",
                "avatar generation",
            ))
        })?,
    ));
    methods.push((
        ("AvatarCreationService", "PrepareAvatarForPreviewAsync"),
        lua.create_function(|_, (this, model): (AnyUserData, Value)| {
            receiver(
                &this,
                "AvatarCreationService",
                "PrepareAvatarForPreviewAsync",
            )?;
            let model = instance_argument(&model, "PrepareAvatarForPreviewAsync", 1)?;
            if !model.is_a("Model") {
                return Err(mlua::Error::RuntimeError(format!(
                    "invalid argument #1 to 'PrepareAvatarForPreviewAsync' (Model expected, got \
                     {})",
                    model.class_name()
                )));
            }
            Err::<(), _>(fail(
                "AvatarCreationService:PrepareAvatarForPreviewAsync",
                "avatar generation",
            ))
        })?,
    ));
    methods.push((
        ("AvatarCreationService", "PromptCreateAvatarAssetAsync"),
        lua.create_function(
            |_,
             (this, token, player, asset, asset_type): (
                AnyUserData,
                String,
                Value,
                Value,
                Value,
            )| {
                receiver(
                    &this,
                    "AvatarCreationService",
                    "PromptCreateAvatarAssetAsync",
                )?;
                let _ = token;
                player_argument(&player, "PromptCreateAvatarAssetAsync", 2)?;
                instance_argument(&asset, "PromptCreateAvatarAssetAsync", 3)?;
                enum_argument(
                    &asset_type,
                    "AvatarAssetType",
                    "PromptCreateAvatarAssetAsync",
                    4,
                )?;
                Err::<(), _>(fail(
                    "AvatarCreationService:PromptCreateAvatarAssetAsync",
                    "avatar creation",
                ))
            },
        )?,
    ));
    methods.push((
        ("AvatarCreationService", "PromptCreateAvatarAsync"),
        lua.create_function(
            |_, (this, token, player, description): (AnyUserData, String, Value, Value)| {
                receiver(&this, "AvatarCreationService", "PromptCreateAvatarAsync")?;
                let _ = token;
                player_argument(&player, "PromptCreateAvatarAsync", 2)?;
                let description = instance_argument(&description, "PromptCreateAvatarAsync", 3)?;
                if !description.is_a("HumanoidDescription") {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #3 to 'PromptCreateAvatarAsync' (HumanoidDescription \
                         expected, got {})",
                        description.class_name()
                    )));
                }
                Err::<(), _>(fail(
                    "AvatarCreationService:PromptCreateAvatarAsync",
                    "avatar creation",
                ))
            },
        )?,
    ));
    methods.push((
        ("AvatarCreationService", "PromptCreateMakeupAsync"),
        lua.create_function(
            |_, (this, player, entries, head): (AnyUserData, Value, Table, Option<Value>)| {
                receiver(&this, "AvatarCreationService", "PromptCreateMakeupAsync")?;
                player_argument(&player, "PromptCreateMakeupAsync", 1)?;
                let _ = (entries, head);
                Err::<(), _>(fail(
                    "AvatarCreationService:PromptCreateMakeupAsync",
                    "avatar creation",
                ))
            },
        )?,
    ));
    methods.push((
        (
            "AvatarCreationService",
            "PromptSelectAvatarGenerationImageAsync",
        ),
        lua.create_function(|_, (this, player): (AnyUserData, Value)| {
            let (_, host) = receiver(
                &this,
                "AvatarCreationService",
                "PromptSelectAvatarGenerationImageAsync",
            )?;
            require_server(
                &host,
                "AvatarCreationService:PromptSelectAvatarGenerationImageAsync",
            )?;
            player_argument(&player, "PromptSelectAvatarGenerationImageAsync", 1)?;
            Err::<(), _>(fail(
                "AvatarCreationService:PromptSelectAvatarGenerationImageAsync",
                "avatar generation",
            ))
        })?,
    ));
    methods.push((
        (
            "AvatarCreationService",
            "RequestAvatarGenerationSessionAsync",
        ),
        lua.create_function(
            |_, (this, player, callback): (AnyUserData, Value, Function)| {
                let (_, host) = receiver(
                    &this,
                    "AvatarCreationService",
                    "RequestAvatarGenerationSessionAsync",
                )?;
                require_server(
                    &host,
                    "AvatarCreationService:RequestAvatarGenerationSessionAsync",
                )?;
                player_argument(&player, "RequestAvatarGenerationSessionAsync", 1)?;
                let _ = callback;
                Err::<(), _>(fail(
                    "AvatarCreationService:RequestAvatarGenerationSessionAsync",
                    "avatar generation",
                ))
            },
        )?,
    ));
    methods.push((
        ("AvatarCreationService", "ValidateUGCAccessoryAsync"),
        lua.create_function(
            |_, (this, player, accessory, kind): (AnyUserData, Value, Value, Value)| {
                receiver(&this, "AvatarCreationService", "ValidateUGCAccessoryAsync")?;
                player_argument(&player, "ValidateUGCAccessoryAsync", 1)?;
                instance_argument(&accessory, "ValidateUGCAccessoryAsync", 2)?;
                enum_argument(&kind, "AccessoryType", "ValidateUGCAccessoryAsync", 3)?;
                Err::<(), _>(fail(
                    "AvatarCreationService:ValidateUGCAccessoryAsync",
                    "avatar validation",
                ))
            },
        )?,
    ));
    methods.push((
        ("AvatarCreationService", "ValidateUGCBodyPartAsync"),
        lua.create_function(
            |_, (this, player, body, kind): (AnyUserData, Value, Value, Value)| {
                receiver(&this, "AvatarCreationService", "ValidateUGCBodyPartAsync")?;
                player_argument(&player, "ValidateUGCBodyPartAsync", 1)?;
                instance_argument(&body, "ValidateUGCBodyPartAsync", 2)?;
                enum_argument(&kind, "BodyPart", "ValidateUGCBodyPartAsync", 3)?;
                Err::<(), _>(fail(
                    "AvatarCreationService:ValidateUGCBodyPartAsync",
                    "avatar validation",
                ))
            },
        )?,
    ));
    methods.push((
        ("AvatarCreationService", "ValidateUGCFullBodyAsync"),
        lua.create_function(
            |_, (this, player, description): (AnyUserData, Value, Value)| {
                receiver(&this, "AvatarCreationService", "ValidateUGCFullBodyAsync")?;
                player_argument(&player, "ValidateUGCFullBodyAsync", 1)?;
                let description = instance_argument(&description, "ValidateUGCFullBodyAsync", 2)?;
                if !description.is_a("HumanoidDescription") {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #2 to 'ValidateUGCFullBodyAsync' (HumanoidDescription \
                     expected, got {})",
                        description.class_name()
                    )));
                }
                Err::<(), _>(fail(
                    "AvatarCreationService:ValidateUGCFullBodyAsync",
                    "avatar validation",
                ))
            },
        )?,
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

/// A service receiver.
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
fn fail(member: &str, service: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "{member} requires the Roblox {service} service, which this client does not have"
    ))
}

/// Requires the server script context.
fn require_server(host: &Rc<RefCell<HostState>>, member: &str) -> mlua::Result<()> {
    if host.borrow().kind == crate::ScriptContextKind::Client {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} can only be called from the server"
        )));
    }
    Ok(())
}

/// An instance argument.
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

/// A `Player` argument.
fn player_argument(value: &Value, member: &str, position: usize) -> mlua::Result<Instance> {
    let player = instance_argument(value, member, position)?;
    if !player.is_a("Player") {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Player expected, got {})",
            player.class_name()
        )));
    }
    Ok(player)
}

/// A `MeshPart` argument.
fn mesh_part_argument(value: &Value, member: &str, position: usize) -> mlua::Result<Instance> {
    let part = instance_argument(value, member, position)?;
    if !part.is_a("MeshPart") {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (MeshPart expected, got {})",
            part.class_name()
        )));
    }
    Ok(part)
}

/// An enum item argument.
fn enum_argument(
    value: &Value,
    enum_name: &str,
    member: &str,
    position: usize,
) -> mlua::Result<u32> {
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
    Ok(item.value)
}

/// Requires the documented `Prompt` string in a generation inputs table.
fn prompt_input(inputs: &Table, member: &str) -> mlua::Result<()> {
    match inputs.get::<Value>("Prompt")? {
        Value::String(text) if !text.as_bytes().is_empty() => Ok(()),
        Value::Nil => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (inputs.Prompt is required)"
        ))),
        _ => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (inputs.Prompt must be a string)"
        ))),
    }
}

/// Requires a string field in a parameter table.
fn required_string(params: &Table, key: &str, member: &str, position: usize) -> mlua::Result<()> {
    match params.get::<Value>(key)? {
        Value::String(_) => Ok(()),
        _ => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' ({key} must be a string)"
        ))),
    }
}
