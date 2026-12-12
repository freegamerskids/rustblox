//! `AvatarEditorService`: local accessory classification and typed remote failures.
//!
//! The public class reference
//! (`https://create.roblox.com/docs/reference/engine/classes/AvatarEditorService`)
//! splits this service in two:
//!
//! - `GetAccessoryType` is a pure lookup: it maps an `Enum.AvatarAssetType`
//!   to the `Enum.AccessoryType` slot that asset occupies. It returns
//!   immediately, performs no web request, and answers
//!   `Enum.AccessoryType.Unknown` for asset types that are not accessories
//!   (animations, body parts, makeup, and so on). This host implements it.
//! - every other member reads or writes Roblox's avatar rules, catalog,
//!   inventory or outfit service. A live client cannot answer those offline,
//!   so each member validates its documented argument types and limits first
//!   and then raises the reference client's disabled-universe message
//!   (`AvatarEditorService is disabled for this universe.`) for the calls the
//!   reference refuses for that reason, or a typed failure naming the missing
//!   service (`AvatarEditorService:<Name> requires the Roblox <service>
//!   service, which this client does not have`).
//!
//! The reflected signature is the source of record:
//! `GetAccessoryType(avatarAssetType: Enum.AvatarAssetType): Enum.AccessoryType`.
//! It takes an asset-type enum rather than an instance and has no instance
//! overload; the pinned `Full-API-Dump.json` declares no such signature, and
//! neither does this module.
//!
//! The deprecated non-`Async` twins keep the reference behaviour of calling
//! the same implementation: they share the `Async` member's argument
//! validation. Their failure carries their own name prefix, and the entry
//! points the reference refuses outright for a disabled universe
//! (`CheckApplyDefaultClothing`, `ConformToAvatarRules`, `SearchCatalog`)
//! raise the disabled message.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Lua, Table, Value};

use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::InstanceData;

/// The reference client's refusal when the universe disables avatar editing.
const DISABLED: &str = "AvatarEditorService is disabled for this universe.";

/// The Roblox web service behind the avatar-rules members.
const AVATAR_RULES: &str = "avatar rules";
/// The Roblox web service behind the catalog members.
const AVATAR_CATALOG: &str = "avatar catalog";
/// The Roblox web service behind the inventory members.
const AVATAR_INVENTORY: &str = "avatar inventory";
/// The Roblox web service behind the outfit members.
const AVATAR_OUTFIT: &str = "avatar outfit";

/// How a member fails once its arguments are valid.
#[derive(Clone, Copy)]
enum Missing {
    /// The reference refuses the call because the universe disables avatar
    /// editing; it raises [`DISABLED`] verbatim.
    Disabled,
    /// The call needs one of Roblox's avatar web services.
    Service(&'static str),
}

/// The typed error for a call this client cannot complete.
fn missing_error(member: &str, missing: Missing) -> mlua::Error {
    match missing {
        Missing::Disabled => mlua::Error::RuntimeError(DISABLED.to_owned()),
        Missing::Service(service) => mlua::Error::RuntimeError(format!(
            "AvatarEditorService:{member} requires the Roblox {service} service, \
             which this client does not have"
        )),
    }
}

/// The class name of an instance argument, if it is an instance at all.
fn instance_class(value: &AnyUserData) -> Option<String> {
    value
        .borrow::<InstanceData>()
        .ok()
        .map(|data| data.instance.class_name().to_owned())
}

/// Requires an `AvatarEditorService` receiver.
fn avatar_editor_service(this: &AnyUserData, member: &str) -> mlua::Result<()> {
    if instance_class(this).as_deref() != Some("AvatarEditorService") {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is an AvatarEditorService method"
        )));
    }
    Ok(())
}

/// Validates an enum item argument and returns its item name.
///
/// This is the argument error the reflected signature implies: a value that
/// is not an item of `enum_name` cannot satisfy the declared parameter type.
fn enum_item(value: &AnyUserData, enum_name: &str, member: &str) -> mlua::Result<String> {
    let invalid = || {
        mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.{enum_name} expected)"
        ))
    };
    let Ok(item) = value.borrow::<crate::enum_api::EnumItemData>() else {
        return Err(invalid());
    };
    if item.enum_name != enum_name {
        return Err(invalid());
    }
    Ok(item.item_name.clone())
}

/// Whether a value is an item of `enum_name`.
fn matches_enum(value: &Value, enum_name: &str) -> bool {
    match value {
        Value::UserData(userdata) => userdata
            .borrow::<crate::enum_api::EnumItemData>()
            .is_ok_and(|item| item.enum_name == enum_name),
        _ => false,
    }
}

/// Reads an integer-valued Lua number.
fn whole_number(value: &Value) -> Option<i64> {
    match value {
        Value::Integer(value) => Some(*value),
        Value::Number(value)
            if value.is_finite()
                && value.fract() == 0.0
                && *value >= i64::MIN as f64
                && *value <= i64::MAX as f64 =>
        {
            Some(*value as i64)
        }
        _ => None,
    }
}

/// Validates a required `HumanoidDescription` argument.
fn humanoid_description(value: &AnyUserData, member: &str, argument: &str) -> mlua::Result<()> {
    if instance_class(value).as_deref() != Some("HumanoidDescription") {
        return Err(mlua::Error::RuntimeError(format!(
            "AvatarEditorService:{member} expected {argument} to be a HumanoidDescription"
        )));
    }
    Ok(())
}

/// The documented `AccessoryType` for an `AvatarAssetType` name.
///
/// Accessories and layered-clothing asset types occupy a slot; every other
/// asset type (animations, body parts, makeup, heads, backgrounds, spawn
/// effects, gear) has no accessory slot and maps to `Unknown`.
fn accessory_type_for(asset_type: &str) -> &'static str {
    match asset_type {
        "TShirt" | "TShirtAccessory" => "TShirt",
        "Hat" => "Hat",
        "Shirt" | "ShirtAccessory" => "Shirt",
        "Pants" | "PantsAccessory" => "Pants",
        "Face" | "FaceAccessory" => "Face",
        "HairAccessory" => "Hair",
        "NeckAccessory" => "Neck",
        "ShoulderAccessory" => "Shoulder",
        "FrontAccessory" => "Front",
        "BackAccessory" => "Back",
        "WaistAccessory" => "Waist",
        "JacketAccessory" => "Jacket",
        "SweaterAccessory" => "Sweater",
        "ShortsAccessory" => "Shorts",
        "LeftShoeAccessory" => "LeftShoe",
        "RightShoeAccessory" => "RightShoe",
        "DressSkirtAccessory" => "DressSkirt",
        "EyebrowAccessory" => "Eyebrow",
        "EyelashAccessory" => "Eyelash",
        _ => "Unknown",
    }
}

/// Validates and counts an `itemIds` array, rejecting more than 100 entries.
fn item_id_array(item_ids: &Table, member: &str) -> mlua::Result<usize> {
    let mut count = 0;
    for entry in item_ids.clone().sequence_values::<Value>() {
        let entry = entry?;
        if whole_number(&entry).is_none() {
            return Err(mlua::Error::RuntimeError(format!(
                "AvatarEditorService:{member} unexpected value in itemIds, must be an int"
            )));
        }
        count += 1;
    }
    Ok(count)
}

/// Validates a table of enum items.
fn enum_array(table: &Table, enum_name: &str, member: &str, argument: &str) -> mlua::Result<()> {
    for entry in table.clone().sequence_values::<Value>() {
        let entry = entry?;
        if !matches_enum(&entry, enum_name) {
            return Err(mlua::Error::RuntimeError(format!(
                "AvatarEditorService:{member} unexpected value in {argument}, \
                 must be a member of Enum.{enum_name}"
            )));
        }
    }
    Ok(())
}

/// The argument error for one field of `CatalogSearchParams`.
fn invalid_search_field(member: &str, field: &str, expected: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "AvatarEditorService:{member} invalid value for searchParameters.{field}, {expected}"
    ))
}

/// Validates the documented `CatalogSearchParams` fields.
///
/// The datatype is not bound in this host, so a plain table stands in for it;
/// every field the reference validates when the search is launched is checked
/// here first.
fn catalog_search_params(params: &Table, member: &str) -> mlua::Result<()> {
    for field in ["SearchKeyword", "CreatorName"] {
        let value = params.raw_get::<Value>(field)?;
        if !value.is_nil() && !value.is_string() {
            return Err(invalid_search_field(member, field, "a string expected"));
        }
    }
    let include_off_sale = params.raw_get::<Value>("IncludeOffSale")?;
    if !include_off_sale.is_nil() && !include_off_sale.is_boolean() {
        return Err(invalid_search_field(
            member,
            "IncludeOffSale",
            "a boolean expected",
        ));
    }
    for field in ["MinPrice", "MaxPrice", "CreatorId"] {
        let value = params.raw_get::<Value>(field)?;
        if value.is_nil() {
            continue;
        }
        match whole_number(&value) {
            Some(number) if number >= 0 => {}
            Some(_) => {
                return Err(invalid_search_field(
                    member,
                    field,
                    "a non-negative integer expected",
                ));
            }
            None => {
                return Err(invalid_search_field(member, field, "an integer expected"));
            }
        }
    }
    for (field, enum_name) in [
        ("SortType", "CatalogSortType"),
        ("SortAggregation", "CatalogSortAggregation"),
        ("CategoryFilter", "CatalogCategoryFilter"),
        ("SalesTypeFilter", "SalesTypeFilter"),
        ("CreatorType", "CreatorTypeFilter"),
    ] {
        let value = params.raw_get::<Value>(field)?;
        if !value.is_nil() && !matches_enum(&value, enum_name) {
            return Err(invalid_search_field(
                member,
                field,
                &format!("Enum.{enum_name} expected"),
            ));
        }
    }
    for (field, enum_name) in [
        ("BundleTypes", "BundleType"),
        ("AssetTypes", "AvatarAssetType"),
    ] {
        let value = params.raw_get::<Value>(field)?;
        if value.is_nil() {
            continue;
        }
        let Value::Table(table) = value else {
            return Err(invalid_search_field(member, field, "an array expected"));
        };
        enum_array(&table, enum_name, member, field)?;
    }
    let limit = params.raw_get::<Value>("Limit")?;
    if !limit.is_nil() {
        let valid = matches!(whole_number(&limit), Some(10 | 28 | 30 | 60 | 120));
        if !valid {
            return Err(invalid_search_field(
                member,
                "Limit",
                "10, 28, 30, 60, or 120 expected",
            ));
        }
    }
    Ok(())
}

/// The shared `HumanoidDescription` path of the default-clothing and
/// conform-to-rules families: validate the description, then fail.
fn description_failure(
    member: &str,
    description: &AnyUserData,
    missing: Missing,
) -> mlua::Result<Value> {
    if instance_class(description).as_deref() != Some("HumanoidDescription") {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} got invalid value for humanoidDescription"
        )));
    }
    Err(missing_error(member, missing))
}

/// `GetAvatarRules(Async)`: no arguments beyond the receiver.
fn avatar_rules(member: &str, missing: Missing) -> mlua::Result<Value> {
    Err(missing_error(member, missing))
}

/// `GetBatchItemDetails(Async)`: validate ids and type, then fail.
fn batch_item_details(
    member: &str,
    item_ids: &Table,
    item_type: &AnyUserData,
    missing: Missing,
) -> mlua::Result<Value> {
    let count = item_id_array(item_ids, member)?;
    if count > 100 {
        return Err(mlua::Error::RuntimeError(format!(
            "AvatarEditorService:{member} can request at most 100 item IDs, got {count}"
        )));
    }
    enum_item(item_type, "AvatarItemType", member)?;
    Err(missing_error(member, missing))
}

/// `GetBundlesByAssetIdAsync`: validate the page limit, then fail.
fn bundles_by_asset_id(
    member: &str,
    _asset_id: i64,
    limit: Option<i64>,
    missing: Missing,
) -> mlua::Result<Value> {
    let limit = limit.unwrap_or(10);
    if !matches!(limit, 10 | 25 | 50 | 100) {
        return Err(mlua::Error::RuntimeError(format!(
            "AvatarEditorService:{member} limit must be 10, 25, 50, or 100"
        )));
    }
    Err(missing_error(member, missing))
}

/// `GetFavorite(Async)`: validate the item and type, then fail.
fn favorite(
    member: &str,
    _item_id: i64,
    item_type: &AnyUserData,
    missing: Missing,
) -> mlua::Result<Value> {
    enum_item(item_type, "AvatarItemType", member)?;
    Err(missing_error(member, missing))
}

/// `GetHeadShapesAsync`: no arguments beyond the receiver.
fn head_shapes(member: &str, missing: Missing) -> mlua::Result<Value> {
    Err(missing_error(member, missing))
}

/// `GetInventory(Async)`: validate the asset-type filter, then fail.
fn inventory(member: &str, asset_types: &Table, missing: Missing) -> mlua::Result<Value> {
    enum_array(asset_types, "AvatarAssetType", member, "assetTypes")?;
    Err(missing_error(member, missing))
}

/// `GetItemDetails(Async)`: validate the item and type, then fail.
fn item_details(
    member: &str,
    _item_id: i64,
    item_type: &AnyUserData,
    missing: Missing,
) -> mlua::Result<Value> {
    enum_item(item_type, "AvatarItemType", member)?;
    Err(missing_error(member, missing))
}

/// `GetOutfitDetails(Async)`: validate the outfit id, then fail.
fn outfit_details(member: &str, _outfit_id: i64, missing: Missing) -> mlua::Result<Value> {
    Err(missing_error(member, missing))
}

/// `GetOutfits(Async)`: validate the optional filters, then fail.
fn outfits(
    member: &str,
    outfit_source: Option<&AnyUserData>,
    outfit_type: Option<&AnyUserData>,
    missing: Missing,
) -> mlua::Result<Value> {
    if let Some(outfit_source) = outfit_source {
        enum_item(outfit_source, "OutfitSource", member)?;
    }
    if let Some(outfit_type) = outfit_type {
        enum_item(outfit_type, "OutfitType", member)?;
    }
    Err(missing_error(member, missing))
}

/// `GetRecommendedAssets(Async)`: validate the asset type, then fail.
fn recommended_assets(
    member: &str,
    asset_type: &AnyUserData,
    _context_asset_id: Option<i64>,
    missing: Missing,
) -> mlua::Result<Value> {
    enum_item(asset_type, "AvatarAssetType", member)?;
    Err(missing_error(member, missing))
}

/// `GetRecommendedBundles(Async)`: validate the bundle id, then fail.
fn recommended_bundles(member: &str, _bundle_id: i64, missing: Missing) -> mlua::Result<Value> {
    Err(missing_error(member, missing))
}

/// `SearchCatalog(Async)`: validate the search parameters, then fail.
fn search_catalog(member: &str, params: &Table, missing: Missing) -> mlua::Result<Value> {
    catalog_search_params(params, member)?;
    Err(missing_error(member, missing))
}

/// `PromptCreateOutfit`: validate every documented argument, then fail.
fn prompt_create_outfit(
    member: &str,
    outfit: &AnyUserData,
    rig_type: &AnyUserData,
    outfit_options: Option<&Table>,
    outfit_type: Option<&AnyUserData>,
) -> mlua::Result<Value> {
    humanoid_description(outfit, member, "outfit")?;
    enum_item(rig_type, "HumanoidRigType", member)?;
    if let Some(outfit_options) = outfit_options
        && outfit_options
            .clone()
            .pairs::<Value, Value>()
            .next()
            .is_some()
    {
        return Err(mlua::Error::RuntimeError(format!(
            "AvatarEditorService:{member} outfitOptions is reserved and must be \
             empty or omitted"
        )));
    }
    if let Some(outfit_type) = outfit_type {
        let name = enum_item(outfit_type, "OutfitType", member)?;
        if name != "Avatar" && name != "Makeup" {
            return Err(mlua::Error::RuntimeError(
                "PromptCreateOutfit: outfitType is not supported. \
                 Only Avatar and Makeup are accepted."
                    .to_owned(),
            ));
        }
    }
    Err(missing_error(member, Missing::Disabled))
}

/// `PromptSaveAvatar`: validate the description and rig type, then fail.
fn prompt_save_avatar(
    member: &str,
    description: &AnyUserData,
    rig_type: &AnyUserData,
) -> mlua::Result<Value> {
    humanoid_description(description, member, "humanoidDescription")?;
    enum_item(rig_type, "HumanoidRigType", member)?;
    Err(missing_error(member, Missing::Disabled))
}

/// `PromptSetFavorite`: validate the item, type and flag, then fail.
fn prompt_set_favorite(
    member: &str,
    _item_id: i64,
    item_type: &AnyUserData,
    _should_favorite: bool,
) -> mlua::Result<Value> {
    enum_item(item_type, "AvatarItemType", member)?;
    Err(missing_error(member, Missing::Disabled))
}

/// `PromptUpdateOutfit`: validate the id, description and rig type, then fail.
fn prompt_update_outfit(
    member: &str,
    _outfit_id: i64,
    updated_outfit: &AnyUserData,
    rig_type: &AnyUserData,
) -> mlua::Result<Value> {
    humanoid_description(updated_outfit, member, "updatedOutfit")?;
    enum_item(rig_type, "HumanoidRigType", member)?;
    Err(missing_error(member, Missing::Disabled))
}

/// Installs the `AvatarEditorService` member functions into the context.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: Vec<(&'static str, mlua::Function)> = Vec::new();

    // `GetAccessoryType` is the one local member: a pure avatar asset-type to
    // accessory-type lookup.
    {
        let host = Rc::clone(host);
        let function = lua.create_function(
            move |lua, (this, asset_type): (AnyUserData, AnyUserData)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetAccessoryType")?;
                let asset_type = enum_item(&asset_type, "AvatarAssetType", "GetAccessoryType")?;
                let accessory_type = accessory_type_for(&asset_type);
                Ok(Value::UserData(crate::enum_api::item_value(
                    lua,
                    &host,
                    "AccessoryType",
                    accessory_type,
                )?))
            },
        )?;
        methods.push(("GetAccessoryType", function));
    }

    // Default-clothing rules come from the avatar rules document. The async
    // member reports the missing service; the deprecated twin is part of the
    // surface the reference disables for a universe that turns off avatar
    // editing.
    {
        let function = lua.create_function(
            move |_, (this, description): (AnyUserData, AnyUserData)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "CheckApplyDefaultClothingAsync")?;
                description_failure(
                    "CheckApplyDefaultClothingAsync",
                    &description,
                    Missing::Service(AVATAR_RULES),
                )
            },
        )?;
        methods.push(("CheckApplyDefaultClothingAsync", function));
    }
    {
        let function = lua.create_function(
            move |_, (this, description): (AnyUserData, AnyUserData)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "CheckApplyDefaultClothing")?;
                description_failure("CheckApplyDefaultClothing", &description, Missing::Disabled)
            },
        )?;
        methods.push(("CheckApplyDefaultClothing", function));
    }

    // Conforming a description needs the avatar rules document too.
    {
        let function = lua.create_function(
            move |_, (this, description): (AnyUserData, AnyUserData)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "ConformToAvatarRulesAsync")?;
                description_failure(
                    "ConformToAvatarRulesAsync",
                    &description,
                    Missing::Service(AVATAR_RULES),
                )
            },
        )?;
        methods.push(("ConformToAvatarRulesAsync", function));
    }
    {
        let function = lua.create_function(
            move |_, (this, description): (AnyUserData, AnyUserData)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "ConformToAvatarRules")?;
                description_failure("ConformToAvatarRules", &description, Missing::Disabled)
            },
        )?;
        methods.push(("ConformToAvatarRules", function));
    }

    // The avatar rules document is remote.
    {
        let function = lua.create_function(move |_, this: AnyUserData| -> mlua::Result<Value> {
            avatar_editor_service(&this, "GetAvatarRulesAsync")?;
            avatar_rules("GetAvatarRulesAsync", Missing::Service(AVATAR_RULES))
        })?;
        methods.push(("GetAvatarRulesAsync", function));
    }
    {
        let function = lua.create_function(move |_, this: AnyUserData| -> mlua::Result<Value> {
            avatar_editor_service(&this, "GetAvatarRules")?;
            avatar_rules("GetAvatarRules", Missing::Service(AVATAR_RULES))
        })?;
        methods.push(("GetAvatarRules", function));
    }

    // Item details come from the catalog service.
    {
        let function = lua.create_function(
            move |_,
                  (this, item_ids, item_type): (AnyUserData, Table, AnyUserData)|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetBatchItemDetailsAsync")?;
                batch_item_details(
                    "GetBatchItemDetailsAsync",
                    &item_ids,
                    &item_type,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetBatchItemDetailsAsync", function));
    }
    {
        let function = lua.create_function(
            move |_,
                  (this, item_ids, item_type): (AnyUserData, Table, AnyUserData)|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetBatchItemDetails")?;
                batch_item_details(
                    "GetBatchItemDetails",
                    &item_ids,
                    &item_type,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetBatchItemDetails", function));
    }

    {
        let function = lua.create_function(
            move |_,
                  (this, asset_id, limit): (AnyUserData, i64, Option<i64>)|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetBundlesByAssetIdAsync")?;
                bundles_by_asset_id(
                    "GetBundlesByAssetIdAsync",
                    asset_id,
                    limit,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetBundlesByAssetIdAsync", function));
    }

    // Favorites are read and written through the catalog service.
    {
        let function = lua.create_function(
            move |_,
                  (this, item_id, item_type): (AnyUserData, i64, AnyUserData)|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetFavoriteAsync")?;
                favorite(
                    "GetFavoriteAsync",
                    item_id,
                    &item_type,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetFavoriteAsync", function));
    }
    {
        let function = lua.create_function(
            move |_,
                  (this, item_id, item_type): (AnyUserData, i64, AnyUserData)|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetFavorite")?;
                favorite(
                    "GetFavorite",
                    item_id,
                    &item_type,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetFavorite", function));
    }

    // Head shapes come from the player's inventory.
    {
        let function = lua.create_function(move |_, this: AnyUserData| -> mlua::Result<Value> {
            avatar_editor_service(&this, "GetHeadShapesAsync")?;
            head_shapes("GetHeadShapesAsync", Missing::Service(AVATAR_INVENTORY))
        })?;
        methods.push(("GetHeadShapesAsync", function));
    }

    // The inventory listing needs the inventory service.
    {
        let function = lua.create_function(
            move |_, (this, asset_types): (AnyUserData, Table)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetInventoryAsync")?;
                inventory(
                    "GetInventoryAsync",
                    &asset_types,
                    Missing::Service(AVATAR_INVENTORY),
                )
            },
        )?;
        methods.push(("GetInventoryAsync", function));
    }
    {
        let function = lua.create_function(
            move |_, (this, asset_types): (AnyUserData, Table)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetInventory")?;
                inventory(
                    "GetInventory",
                    &asset_types,
                    Missing::Service(AVATAR_INVENTORY),
                )
            },
        )?;
        methods.push(("GetInventory", function));
    }

    // Single-item details come from the catalog service.
    {
        let function = lua.create_function(
            move |_,
                  (this, item_id, item_type): (AnyUserData, i64, AnyUserData)|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetItemDetailsAsync")?;
                item_details(
                    "GetItemDetailsAsync",
                    item_id,
                    &item_type,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetItemDetailsAsync", function));
    }
    {
        let function = lua.create_function(
            move |_,
                  (this, item_id, item_type): (AnyUserData, i64, AnyUserData)|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetItemDetails")?;
                item_details(
                    "GetItemDetails",
                    item_id,
                    &item_type,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetItemDetails", function));
    }

    // Outfit details come from the outfit service.
    {
        let function = lua.create_function(
            move |_, (this, outfit_id): (AnyUserData, i64)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetOutfitDetailsAsync")?;
                outfit_details(
                    "GetOutfitDetailsAsync",
                    outfit_id,
                    Missing::Service(AVATAR_OUTFIT),
                )
            },
        )?;
        methods.push(("GetOutfitDetailsAsync", function));
    }
    {
        let function = lua.create_function(
            move |_, (this, outfit_id): (AnyUserData, i64)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetOutfitDetails")?;
                outfit_details(
                    "GetOutfitDetails",
                    outfit_id,
                    Missing::Service(AVATAR_OUTFIT),
                )
            },
        )?;
        methods.push(("GetOutfitDetails", function));
    }

    // Outfit listings need the outfit service and its two optional filters.
    {
        let function = lua.create_function(
            move |_,
                  (this, outfit_source, outfit_type): (
                AnyUserData,
                Option<AnyUserData>,
                Option<AnyUserData>,
            )|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetOutfitsAsync")?;
                outfits(
                    "GetOutfitsAsync",
                    outfit_source.as_ref(),
                    outfit_type.as_ref(),
                    Missing::Service(AVATAR_OUTFIT),
                )
            },
        )?;
        methods.push(("GetOutfitsAsync", function));
    }
    {
        let function = lua.create_function(
            move |_,
                  (this, outfit_source, outfit_type): (
                AnyUserData,
                Option<AnyUserData>,
                Option<AnyUserData>,
            )|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetOutfits")?;
                outfits(
                    "GetOutfits",
                    outfit_source.as_ref(),
                    outfit_type.as_ref(),
                    Missing::Service(AVATAR_OUTFIT),
                )
            },
        )?;
        methods.push(("GetOutfits", function));
    }

    // Recommendations come from the catalog service.
    {
        let function = lua.create_function(
            move |_,
                  (this, asset_type, context_asset_id): (AnyUserData, AnyUserData, Option<i64>)|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetRecommendedAssetsAsync")?;
                recommended_assets(
                    "GetRecommendedAssetsAsync",
                    &asset_type,
                    context_asset_id,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetRecommendedAssetsAsync", function));
    }
    {
        let function = lua.create_function(
            move |_,
                  (this, asset_type, context_asset_id): (AnyUserData, AnyUserData, Option<i64>)|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetRecommendedAssets")?;
                recommended_assets(
                    "GetRecommendedAssets",
                    &asset_type,
                    context_asset_id,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetRecommendedAssets", function));
    }
    {
        let function = lua.create_function(
            move |_, (this, bundle_id): (AnyUserData, i64)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetRecommendedBundlesAsync")?;
                recommended_bundles(
                    "GetRecommendedBundlesAsync",
                    bundle_id,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetRecommendedBundlesAsync", function));
    }
    {
        let function = lua.create_function(
            move |_, (this, bundle_id): (AnyUserData, i64)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "GetRecommendedBundles")?;
                recommended_bundles(
                    "GetRecommendedBundles",
                    bundle_id,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("GetRecommendedBundles", function));
    }

    // Catalog search needs the catalog service; its deprecated twin is part
    // of the disabled-avatar-editing surface.
    {
        let function = lua.create_function(
            move |_, (this, parameters): (AnyUserData, Table)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "SearchCatalogAsync")?;
                search_catalog(
                    "SearchCatalogAsync",
                    &parameters,
                    Missing::Service(AVATAR_CATALOG),
                )
            },
        )?;
        methods.push(("SearchCatalogAsync", function));
    }
    {
        let function = lua.create_function(
            move |_, (this, parameters): (AnyUserData, Table)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "SearchCatalog")?;
                search_catalog("SearchCatalog", &parameters, Missing::Disabled)
            },
        )?;
        methods.push(("SearchCatalog", function));
    }

    // The prompt family opens the avatar editor UI, which this host does not
    // have. Each member validates its documented arguments and then raises
    // the reference's disabled-universe message.
    {
        let function = lua.create_function(move |_, this: AnyUserData| -> mlua::Result<Value> {
            avatar_editor_service(&this, "PromptAllowInventoryReadAccess")?;
            Err(missing_error(
                "PromptAllowInventoryReadAccess",
                Missing::Disabled,
            ))
        })?;
        methods.push(("PromptAllowInventoryReadAccess", function));
    }
    {
        let function = lua.create_function(
            move |_,
                  (this, outfit, rig_type, outfit_options, outfit_type): (
                AnyUserData,
                AnyUserData,
                AnyUserData,
                Option<Table>,
                Option<AnyUserData>,
            )|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "PromptCreateOutfit")?;
                prompt_create_outfit(
                    "PromptCreateOutfit",
                    &outfit,
                    &rig_type,
                    outfit_options.as_ref(),
                    outfit_type.as_ref(),
                )
            },
        )?;
        methods.push(("PromptCreateOutfit", function));
    }
    {
        let function = lua.create_function(
            move |_, (this, _outfit_id): (AnyUserData, i64)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "PromptDeleteOutfit")?;
                Err(missing_error("PromptDeleteOutfit", Missing::Disabled))
            },
        )?;
        methods.push(("PromptDeleteOutfit", function));
    }
    {
        let function = lua.create_function(
            move |_, (this, _outfit_id): (AnyUserData, i64)| -> mlua::Result<Value> {
                avatar_editor_service(&this, "PromptRenameOutfit")?;
                Err(missing_error("PromptRenameOutfit", Missing::Disabled))
            },
        )?;
        methods.push(("PromptRenameOutfit", function));
    }
    {
        let function = lua.create_function(
            move |_,
                  (this, description, rig_type): (AnyUserData, AnyUserData, AnyUserData)|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "PromptSaveAvatar")?;
                prompt_save_avatar("PromptSaveAvatar", &description, &rig_type)
            },
        )?;
        methods.push(("PromptSaveAvatar", function));
    }
    {
        let function = lua.create_function(
            move |_,
                  (this, item_id, item_type, should_favorite): (
                AnyUserData,
                i64,
                AnyUserData,
                bool,
            )|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "PromptSetFavorite")?;
                prompt_set_favorite("PromptSetFavorite", item_id, &item_type, should_favorite)
            },
        )?;
        methods.push(("PromptSetFavorite", function));
    }
    {
        let function = lua.create_function(
            move |_,
                  (this, outfit_id, updated_outfit, rig_type): (
                AnyUserData,
                i64,
                AnyUserData,
                AnyUserData,
            )|
                  -> mlua::Result<Value> {
                avatar_editor_service(&this, "PromptUpdateOutfit")?;
                prompt_update_outfit("PromptUpdateOutfit", outfit_id, &updated_outfit, &rig_type)
            },
        )?;
        methods.push(("PromptUpdateOutfit", function));
    }

    let mut state = host.borrow_mut();
    for (name, function) in methods {
        state.functions.service_methods.insert(
            ("AvatarEditorService".to_owned(), name.to_owned()),
            function,
        );
    }
    Ok(())
}
