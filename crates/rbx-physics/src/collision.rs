//! Collision groups and no-collision pair exceptions.

use std::collections::HashMap;
use std::error::Error;
use std::fmt;

use crate::part::PartId;

/// The reserved collision group every world starts with.
pub const DEFAULT_GROUP: &str = "Default";
/// The maximum number of registered collision groups, including `Default`.
pub const MAX_COLLISION_GROUPS: usize = 32;

/// Why a collision-group operation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollisionGroupError {
    /// `Default` may not be registered, renamed away or unregistered.
    ReservedName,
    /// A group name must not be empty.
    EmptyName,
    /// A group name must not contain a NUL character.
    NulInName,
    /// A group with that name is already registered.
    DuplicateName,
    /// The registry already holds the maximum number of groups.
    TooManyGroups,
    /// One of the groups is not registered.
    UnregisteredGroup,
}

impl fmt::Display for CollisionGroupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            CollisionGroupError::ReservedName => "the Default collision group is reserved",
            CollisionGroupError::EmptyName => "a collision-group name must not be empty",
            CollisionGroupError::NulInName => {
                "a collision-group name must not contain a NUL character"
            }
            CollisionGroupError::DuplicateName => {
                "a collision group with that name is already registered"
            }
            CollisionGroupError::TooManyGroups => "the collision-group registry is full",
            CollisionGroupError::UnregisteredGroup => "the collision group is not registered",
        };
        formatter.write_str(message)
    }
}

impl Error for CollisionGroupError {}

/// One registered group: a name occupying a fixed collision-matrix slot.
#[derive(Debug, Clone)]
struct GroupSlot {
    name: String,
}

/// The per-world collision-group registry and collidability matrix.
///
/// The registry always contains [`DEFAULT_GROUP`]. A part may hold a name
/// that is no longer registered; such a part behaves as `Default` until the
/// name is registered again.
#[derive(Debug, Clone)]
pub struct CollisionGroups {
    slots: Vec<Option<GroupSlot>>,
    lookup: HashMap<String, usize>,
    matrix: [[bool; MAX_COLLISION_GROUPS]; MAX_COLLISION_GROUPS],
}

impl Default for CollisionGroups {
    fn default() -> Self {
        Self::new()
    }
}

impl CollisionGroups {
    /// A registry containing only `Default`.
    pub fn new() -> Self {
        let mut groups = Self {
            slots: vec![None; MAX_COLLISION_GROUPS],
            lookup: HashMap::new(),
            matrix: [[true; MAX_COLLISION_GROUPS]; MAX_COLLISION_GROUPS],
        };
        groups.slots[0] = Some(GroupSlot {
            name: DEFAULT_GROUP.to_string(),
        });
        groups.lookup.insert(DEFAULT_GROUP.to_string(), 0);
        groups
    }

    /// The maximum number of registered groups, including `Default`.
    pub fn max_groups(&self) -> usize {
        MAX_COLLISION_GROUPS
    }

    /// The number of registered groups, including `Default`.
    pub fn registered_count(&self) -> usize {
        self.lookup.len()
    }

    /// Whether `name` is registered.
    pub fn is_registered(&self, name: &str) -> bool {
        self.lookup.contains_key(name)
    }

    /// The registered group names, in registration-slot order.
    pub fn registered_names(&self) -> Vec<&str> {
        self.slots
            .iter()
            .flatten()
            .map(|slot| slot.name.as_str())
            .collect()
    }

    /// Registers a group. It starts collidable with every group.
    pub fn register(&mut self, name: &str) -> Result<(), CollisionGroupError> {
        if name == DEFAULT_GROUP {
            return Err(CollisionGroupError::ReservedName);
        }
        validate_name(name)?;
        if self.lookup.contains_key(name) {
            return Err(CollisionGroupError::DuplicateName);
        }
        let Some(slot) = self.slots.iter().position(Option::is_none) else {
            return Err(CollisionGroupError::TooManyGroups);
        };
        self.slots[slot] = Some(GroupSlot {
            name: name.to_string(),
        });
        self.lookup.insert(name.to_string(), slot);
        self.reset_matrix_line(slot);
        Ok(())
    }

    /// Removes a registered group.
    ///
    /// Parts keep the string and behave as `Default`. An unknown name is a
    /// no-op.
    pub fn unregister(&mut self, name: &str) -> Result<(), CollisionGroupError> {
        if name == DEFAULT_GROUP {
            return Err(CollisionGroupError::ReservedName);
        }
        let Some(slot) = self.lookup.remove(name) else {
            return Ok(());
        };
        self.slots[slot] = None;
        self.reset_matrix_line(slot);
        Ok(())
    }

    /// Moves a registered group and its matrix to a new name.
    ///
    /// Parts that still hold the old name become unregistered and behave as
    /// `Default`. A missing source name is a no-op.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), CollisionGroupError> {
        if from == DEFAULT_GROUP || to == DEFAULT_GROUP {
            return Err(CollisionGroupError::ReservedName);
        }
        validate_name(to)?;
        let Some(slot) = self.lookup.get(from).copied() else {
            return Ok(());
        };
        if from == to {
            return Ok(());
        }
        if self.lookup.contains_key(to) {
            return Err(CollisionGroupError::DuplicateName);
        }
        self.lookup.remove(from);
        self.lookup.insert(to.to_string(), slot);
        if let Some(entry) = self.slots[slot].as_mut() {
            entry.name = to.to_string();
        }
        Ok(())
    }

    /// Sets whether two groups may collide, in both directions.
    pub fn set_collidable(
        &mut self,
        first: &str,
        second: &str,
        collidable: bool,
    ) -> Result<(), CollisionGroupError> {
        let first_slot = self
            .lookup
            .get(first)
            .copied()
            .ok_or(CollisionGroupError::UnregisteredGroup)?;
        let second_slot = self
            .lookup
            .get(second)
            .copied()
            .ok_or(CollisionGroupError::UnregisteredGroup)?;
        self.matrix[first_slot][second_slot] = collidable;
        self.matrix[second_slot][first_slot] = collidable;
        Ok(())
    }

    /// The stored collidability of two registered groups.
    ///
    /// Returns `true` when either name is unregistered, matching the public
    /// `CollisionGroupsAreCollidable` behaviour.
    pub fn are_collidable(&self, first: &str, second: &str) -> bool {
        match (self.lookup.get(first), self.lookup.get(second)) {
            (Some(&first_slot), Some(&second_slot)) => self.matrix[first_slot][second_slot],
            _ => true,
        }
    }

    /// The collidability used for a pair of parts.
    ///
    /// Unlike [`CollisionGroups::are_collidable`], an unregistered name is
    /// resolved to `Default`, so an unregistered part group inherits the
    /// default group's matrix row.
    pub fn parts_collidable(&self, first: &str, second: &str) -> bool {
        let first_slot = self.lookup.get(first).copied().unwrap_or(0);
        let second_slot = self.lookup.get(second).copied().unwrap_or(0);
        self.matrix[first_slot][second_slot]
    }

    /// The collidability of a part's group with a query group.
    pub fn query_collidable(&self, part_group: &str, query_group: &str) -> bool {
        self.parts_collidable(part_group, query_group)
    }

    /// The matrix slot of a group name; an unregistered name resolves to the
    /// `Default` slot.
    pub fn slot_of(&self, name: &str) -> usize {
        self.lookup.get(name).copied().unwrap_or(0)
    }

    /// The stored collidability of two matrix slots.
    pub fn slots_collidable(&self, first: usize, second: usize) -> bool {
        let first = first.min(MAX_COLLISION_GROUPS - 1);
        let second = second.min(MAX_COLLISION_GROUPS - 1);
        self.matrix[first][second]
    }

    fn reset_matrix_line(&mut self, slot: usize) {
        for index in 0..MAX_COLLISION_GROUPS {
            self.matrix[slot][index] = true;
            self.matrix[index][slot] = true;
        }
    }
}

fn validate_name(name: &str) -> Result<(), CollisionGroupError> {
    if name.is_empty() {
        return Err(CollisionGroupError::EmptyName);
    }
    if name.contains('\0') {
        return Err(CollisionGroupError::NulInName);
    }
    Ok(())
}

/// A stable no-collision-constraint identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NoCollisionId(u32);

impl NoCollisionId {
    /// Wraps a raw id.
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw numeric id.
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// An enabled or disabled `NoCollisionConstraint` in a world.
///
/// The constraint suppresses contacts and touch events for exactly one
/// unordered pair of parts; it never affects spatial queries.
#[derive(Debug, Clone)]
pub struct NoCollisionConstraint {
    pub(crate) id: NoCollisionId,
    pub(crate) part0: PartId,
    pub(crate) part1: PartId,
    pub(crate) enabled: bool,
}

impl NoCollisionConstraint {
    pub(crate) fn new(id: NoCollisionId, part0: PartId, part1: PartId) -> Self {
        Self {
            id,
            part0,
            part1,
            enabled: true,
        }
    }

    /// The constraint's id.
    pub fn id(&self) -> NoCollisionId {
        self.id
    }

    /// The first filtered part.
    pub fn part0(&self) -> PartId {
        self.part0
    }

    /// The second filtered part.
    pub fn part1(&self) -> PartId {
        self.part1
    }

    /// Whether the exception is active.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether this constraint filters the unordered pair `first`/`second`.
    pub fn matches(&self, first: PartId, second: PartId) -> bool {
        (self.part0 == first && self.part1 == second)
            || (self.part0 == second && self.part1 == first)
    }
}

#[cfg(test)]
mod tests {
    use super::{CollisionGroupError, CollisionGroups, DEFAULT_GROUP, MAX_COLLISION_GROUPS};

    #[test]
    fn default_group_exists_and_is_reserved() {
        let mut groups = CollisionGroups::new();
        assert!(groups.is_registered(DEFAULT_GROUP));
        assert_eq!(groups.max_groups(), MAX_COLLISION_GROUPS);
        assert_eq!(
            groups.register(DEFAULT_GROUP),
            Err(CollisionGroupError::ReservedName)
        );
        assert_eq!(
            groups.unregister(DEFAULT_GROUP),
            Err(CollisionGroupError::ReservedName)
        );
    }

    #[test]
    fn registration_and_duplicates() {
        let mut groups = CollisionGroups::new();
        groups.register("A").expect("first registration");
        groups.register("B").expect("second registration");
        assert!(groups.are_collidable("A", "B"));
        assert_eq!(
            groups.register("A"),
            Err(CollisionGroupError::DuplicateName)
        );
        assert_eq!(groups.register(""), Err(CollisionGroupError::EmptyName));
        assert_eq!(
            groups.register("bad\0name"),
            Err(CollisionGroupError::NulInName)
        );
    }

    #[test]
    fn collidability_is_symmetric() {
        let mut groups = CollisionGroups::new();
        groups.register("A").expect("registered");
        groups.register("B").expect("registered");
        groups
            .set_collidable("A", "B", false)
            .expect("both registered");
        assert!(!groups.are_collidable("A", "B"));
        assert!(!groups.are_collidable("B", "A"));
        groups
            .set_collidable("A", "B", true)
            .expect("both registered");
        assert!(groups.are_collidable("B", "A"));
    }

    #[test]
    fn unregistered_names_collide_publicly_but_resolve_to_default_for_parts() {
        let mut groups = CollisionGroups::new();
        groups.register("A").expect("registered");
        assert!(groups.are_collidable("A", "Nope"));
        assert_eq!(
            groups.set_collidable("A", "Nope", false),
            Err(CollisionGroupError::UnregisteredGroup)
        );
        groups
            .set_collidable("A", DEFAULT_GROUP, false)
            .expect("both registered");
        assert!(groups.are_collidable("A", "Nope"));
        assert!(!groups.parts_collidable("A", "Nope"));
    }

    #[test]
    fn rename_and_unregister() {
        let mut groups = CollisionGroups::new();
        groups.register("A").expect("registered");
        groups.rename("A", "C").expect("the target name is free");
        assert!(!groups.is_registered("A"));
        assert!(groups.is_registered("C"));
        assert!(groups.parts_collidable("A", DEFAULT_GROUP));
        assert!(groups.unregister("B").is_ok());
        groups.register("B").expect("registered");
        groups.unregister("B").expect("registered");
        assert!(!groups.is_registered("B"));
    }

    #[test]
    fn capacity_counts_default() {
        let mut groups = CollisionGroups::new();
        for index in 0..MAX_COLLISION_GROUPS - 1 {
            groups
                .register(&format!("Group{index}"))
                .expect("room for 31 custom groups");
        }
        assert_eq!(groups.registered_count(), MAX_COLLISION_GROUPS);
        assert_eq!(
            groups.register("Overflow"),
            Err(CollisionGroupError::TooManyGroups)
        );
        groups.unregister("Group0").expect("registered");
        groups.register("Reused").expect("a freed slot is reusable");
    }
}
