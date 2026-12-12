//! The `BadgeService` script surface.
//!
//! Badge ids, their display metadata and each player's awards live in a
//! [`BadgeStore`]. The player installs one store on the server and every
//! client, so an award made by a server script reaches the client's
//! `OnBadgeAwarded` event without a network round trip. Offline badge
//! metadata is synthetic: the id names the badge and the creator is unknown.

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, Table, Value};

use crate::error::ScriptError;
use crate::host::HostState;
use crate::instance_api::InstanceData;

/// One player's badge awards and the queue of award events waiting to fire.
#[derive(Debug, Default)]
pub struct BadgeStore {
    awarded: RefCell<HashSet<(i64, i64)>>,
    pending: RefCell<VecDeque<(i64, i64, i64)>>,
    /// The creator id reported by every award; zero offline.
    creator_id: i64,
}

impl BadgeStore {
    /// Builds an empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records an award and queues its client event.
    ///
    /// Returns `false` when the player already holds the badge.
    pub fn award(&self, user_id: i64, badge_id: i64) -> bool {
        let inserted = self.awarded.borrow_mut().insert((user_id, badge_id));
        if inserted {
            self.pending
                .borrow_mut()
                .push_back((user_id, self.creator_id, badge_id));
        }
        inserted
    }

    /// Whether `user_id` holds `badge_id`.
    #[must_use]
    pub fn has(&self, user_id: i64, badge_id: i64) -> bool {
        self.awarded.borrow().contains(&(user_id, badge_id))
    }

    /// The badges `user_id` holds, filtered by `wanted` when it is non-empty.
    #[must_use]
    pub fn owned(&self, user_id: i64, wanted: &[i64]) -> Vec<i64> {
        let awarded = self.awarded.borrow();
        let mut owned: Vec<i64> = awarded
            .iter()
            .filter(|(owner, badge)| *owner == user_id && (wanted.is_empty() || wanted.contains(badge)))
            .map(|(_, badge)| *badge)
            .collect();
        owned.sort_unstable();
        owned
    }

    /// Takes the awards waiting to be delivered to a client.
    pub fn take_pending(&self) -> Vec<(i64, i64, i64)> {
        self.pending.borrow_mut().drain(..).collect()
    }
}

/// The `BadgeService` members answered by the host.
pub(crate) fn member_function(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    if instance.class_name() != "BadgeService" {
        return None;
    }
    let store = host.borrow().badge_store.clone();
    match key {
        "GetBadgeInfoAsync" => {
            let store = store?;
            let _ = store;
            lua.create_function(move |lua, (_this, badge_id): (AnyUserData, i64)| {
                badge_info(lua, badge_id)
            })
            .ok()
        }
        "AwardBadge" | "AwardBadgeAsync" => {
            let store = store?;
            let server = host.borrow().kind == crate::ScriptContextKind::Server;
            lua.create_function(
                move |_lua, (_this, user, badge_id): (AnyUserData, AnyUserData, i64)| {
                    if !server {
                        return Ok(false);
                    }
                    let user_id = player_user_id(&user)?;
                    Ok(store.borrow().award(user_id, badge_id))
                },
            )
            .ok()
        }
        "UserHasBadge" | "UserHasBadgeAsync" => {
            let store = store?;
            lua.create_function(
                move |_lua, (_this, user, badge_id): (AnyUserData, AnyUserData, i64)| {
                    let user_id = player_user_id(&user)?;
                    Ok(store.borrow().has(user_id, badge_id))
                },
            )
            .ok()
        }
        "GetUserBadgesAsync" | "CheckUserBadgesAsync" => {
            let store = store?;
            lua.create_function(
                move |_lua, (_this, user, badge_ids): (AnyUserData, AnyUserData, Option<Table>)| {
                    let user_id = player_user_id(&user)?;
                    let mut wanted = Vec::new();
                    if let Some(badge_ids) = badge_ids {
                        for value in badge_ids.sequence_values::<i64>() {
                            wanted.push(value?);
                        }
                    }
                    Ok(store.borrow().owned(user_id, &wanted))
                },
            )
            .ok()
        }
        "IsDisabled" => lua
            .create_function(|_, (_this, _badge_id): (AnyUserData, i64)| Ok(false))
            .ok(),
        "IsLegal" => lua
            .create_function(|_, (_this, _badge_id): (AnyUserData, i64)| Ok(true))
            .ok(),
        _ => None,
    }
}

/// The documented `GetBadgeInfoAsync` dictionary for an offline badge.
fn badge_info(lua: &Lua, badge_id: i64) -> mlua::Result<Table> {
    let info = lua.create_table()?;
    let name = format!("Badge {badge_id}");
    info.set("Name", name.clone())?;
    info.set("DisplayName", name)?;
    info.set("Description", "")?;
    info.set("IconImageId", 0i64)?;
    info.set("CreatorName", "")?;
    info.set("CreatorTargetId", 0i64)?;
    info.set("IsEnabled", true)?;
    Ok(info)
}

fn player_user_id(user: &AnyUserData) -> mlua::Result<i64> {
    let data = user
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected a Player".to_owned()))?;
    if data.instance.class_name() != "Player" {
        return Err(mlua::Error::RuntimeError("expected a Player".to_owned()));
    }
    Ok(match data.instance.get_property("UserId") {
        Some(rbx_variant::Variant::Int64(value)) => value,
        Some(rbx_variant::Variant::Int32(value)) => i64::from(value),
        Some(rbx_variant::Variant::Float64(value)) => value as i64,
        _ => 0,
    })
}

/// Fires every queued award on the context's `BadgeService`.
pub(crate) fn deliver_awards(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    service: &rbx_dom::Instance,
) -> Result<(), ScriptError> {
    let Some(store) = host.borrow().badge_store.clone() else {
        return Ok(());
    };
    let referent = service.referent();
    let pending = store.borrow().take_pending();
    for (user_id, creator_id, badge_id) in pending {
        crate::signal_api::fire_named(
            lua,
            host,
            referent,
            "OnBadgeAwarded",
            vec![
                Value::Integer(user_id),
                Value::Integer(creator_id),
                Value::Integer(badge_id),
            ],
        )?;
    }
    Ok(())
}
