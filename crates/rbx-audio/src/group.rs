//! `SoundGroup` nesting and the legacy volume/effect chain.

use std::collections::BTreeMap;

use crate::effects::LegacyEffect;
use crate::error::{AudioError, AudioResult, clamp_checked};

/// One `SoundGroup` mixer node.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundGroup {
    /// The group's implementation id.
    pub id: u64,
    volume: f32,
    /// The parent group, when this group nests inside another.
    pub parent: Option<u64>,
    /// The effects attached directly to this group, in child-list order.
    pub effects: Vec<LegacyEffect>,
}

impl SoundGroup {
    /// Builds a group at the documented default volume of 0.5, outside any
    /// parent group and without effects.
    #[must_use]
    pub fn new(id: u64) -> Self {
        Self {
            id,
            volume: 0.5,
            parent: None,
            effects: Vec::new(),
        }
    }

    /// The clamped volume in `0..=10`.
    #[must_use]
    pub const fn volume(&self) -> f32 {
        self.volume
    }

    /// Writes the volume; values clamp to `0..=10` and NaN is rejected.
    pub fn set_volume(&mut self, volume: f32) -> AudioResult<()> {
        self.volume = clamp_checked(volume, 0.0, 10.0)?;
        Ok(())
    }
}

/// The set of `SoundGroup` nodes a `Sound`'s property chain can reach.
#[derive(Debug, Clone, Default)]
pub struct SoundGroups {
    groups: BTreeMap<u64, SoundGroup>,
}

impl SoundGroups {
    /// Builds an empty group set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts or replaces a group.
    pub fn insert(&mut self, group: SoundGroup) {
        self.groups.insert(group.id, group);
    }

    /// Removes a group. A child group that named it as parent becomes a root.
    pub fn remove(&mut self, id: u64) {
        self.groups.remove(&id);
        for group in self.groups.values_mut() {
            if group.parent == Some(id) {
                group.parent = None;
            }
        }
    }

    /// Returns a group by id.
    #[must_use]
    pub fn get(&self, id: u64) -> Option<&SoundGroup> {
        self.groups.get(&id)
    }

    /// Returns a mutable group by id.
    pub fn get_mut(&mut self, id: u64) -> Option<&mut SoundGroup> {
        self.groups.get_mut(&id)
    }

    /// Every group id, in ascending order.
    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.groups.keys().copied()
    }

    /// Walks the group chain from `start` outward to its root.
    ///
    /// The chain is cycle-safe: a parent edge that would revisit a group stops
    /// the walk, so a hand-built set with a cycle still terminates.
    #[must_use]
    pub fn chain(&self, start: Option<u64>) -> Vec<&SoundGroup> {
        let mut chain = Vec::new();
        let mut cursor = start;
        let mut seen = Vec::new();
        while let Some(id) = cursor {
            if seen.contains(&id) {
                break;
            }
            seen.push(id);
            let Some(group) = self.groups.get(&id) else {
                break;
            };
            chain.push(group);
            cursor = group.parent;
        }
        chain
    }

    /// The product of every volume along the chain, including no factor for
    /// an empty chain.
    #[must_use]
    pub fn chain_volume(&self, start: Option<u64>) -> f32 {
        self.chain(start)
            .iter()
            .fold(1.0_f32, |product, group| product * group.volume)
    }

    /// The audible amplitude of a legacy playback:
    /// `sound_volume * chain_volume * rolloff_gain`.
    #[must_use]
    pub fn compose_gain(&self, sound_volume: f32, start: Option<u64>, rolloff_gain: f32) -> f32 {
        sound_volume.clamp(0.0, 10.0) * self.chain_volume(start) * rolloff_gain.clamp(0.0, 1.0)
    }

    /// The effects of the whole chain in processing order.
    ///
    /// The sound's own effects come first, then, from the nearest group to the
    /// root, that group's effects in priority order. Each entry carries the
    /// group id whose effects they are, with `None` for the sound's own.
    #[must_use]
    pub fn ordered_chain_effects(
        &self,
        sound_effects: &[LegacyEffect],
        start: Option<u64>,
    ) -> Vec<(Option<u64>, LegacyEffect)> {
        let mut ordered = Vec::new();
        for &index in &LegacyEffect::processing_order(sound_effects) {
            ordered.push((None, sound_effects[index].clone()));
        }
        for group in self.chain(start) {
            for &index in &LegacyEffect::processing_order(&group.effects) {
                ordered.push((Some(group.id), group.effects[index].clone()));
            }
        }
        ordered
    }

    /// Sets a group's parent group after rejecting a parent cycle.
    ///
    /// A missing group id is rejected.
    pub fn set_parent(&mut self, id: u64, parent: Option<u64>) -> AudioResult<()> {
        if parent == Some(id) {
            return Err(AudioError::ParentCycle);
        }
        if let Some(parent_id) = parent {
            // Reject a parent that is a descendant of `id`, which would make
            // the chain cyclic.
            let mut cursor = Some(parent_id);
            let mut seen = Vec::new();
            while let Some(current) = cursor {
                if current == id {
                    return Err(AudioError::ParentCycle);
                }
                if seen.contains(&current) {
                    break;
                }
                seen.push(current);
                cursor = self.groups.get(&current).and_then(|group| group.parent);
            }
        }
        let Some(group) = self.groups.get_mut(&id) else {
            return Err(AudioError::ParameterOutOfRange);
        };
        group.parent = parent;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
    }

    #[test]
    fn t3_volume_composition() {
        let mut groups = SoundGroups::new();
        let mut a = SoundGroup::new(1);
        a.set_volume(0.5).unwrap();
        groups.insert(a);
        let mut b = SoundGroup::new(2);
        b.set_volume(0.5).unwrap();
        b.parent = Some(1);
        groups.insert(b);

        // Sound volume only.
        approx(groups.compose_gain(1.0, None, 1.0), 1.0);
        approx(groups.compose_gain(0.5, None, 1.0), 0.5);
        // One group.
        approx(groups.compose_gain(0.5, Some(1), 1.0), 0.25);
        // Two groups: nearest first.
        approx(groups.compose_gain(0.5, Some(2), 1.0), 0.125);
        // With rolloff.
        approx(groups.compose_gain(0.5, Some(2), 0.8), 0.1);
        approx(groups.compose_gain(1.0, Some(1), 0.0), 0.0);
        // Clamped volumes.
        let mut doubled = SoundGroup::new(3);
        doubled.set_volume(2.0).unwrap();
        groups.insert(doubled);
        approx(groups.compose_gain(100.0, Some(3), 1.0), 20.0);
        approx(groups.compose_gain(-3.0, Some(1), 1.0), 0.0);
        let mut root = SoundGroup::new(4);
        root.set_volume(12.0).unwrap();
        assert_eq!(root.volume(), 10.0);
        groups.insert(root);
        let mut leaf = SoundGroup::new(5);
        leaf.set_volume(0.5).unwrap();
        leaf.parent = Some(4);
        groups.insert(leaf);
        approx(groups.compose_gain(1.0, Some(5), 1.0), 5.0);
    }

    #[test]
    fn t3_play_local_sound_snapshot() {
        let mut groups = SoundGroups::new();
        for (id, volume) in [(1, 0.5), (2, 0.5)] {
            let mut group = SoundGroup::new(id);
            group.set_volume(volume).unwrap();
            groups.insert(group);
        }
        groups.set_parent(2, Some(1)).unwrap();
        let gain = groups.compose_gain(0.5, Some(2), 1.0);
        approx(gain, 0.125);
        // The snapshot value stays fixed when the chain changes later.
        groups.get_mut(1).unwrap().set_volume(2.0).unwrap();
        approx(gain, 0.125);
    }

    #[test]
    fn chain_order_and_cycle_safety() {
        let mut groups = SoundGroups::new();
        for id in 1..=3 {
            groups.insert(SoundGroup::new(id));
        }
        groups.set_parent(2, Some(1)).unwrap();
        groups.set_parent(3, Some(2)).unwrap();
        let ids: Vec<u64> = groups.chain(Some(3)).iter().map(|group| group.id).collect();
        assert_eq!(ids, [3, 2, 1]);
        assert_eq!(groups.set_parent(1, Some(3)), Err(AudioError::ParentCycle));
        assert_eq!(groups.set_parent(1, Some(1)), Err(AudioError::ParentCycle));
    }

    #[test]
    fn effect_order_along_chain() {
        use crate::effects::LegacyEffectClass;
        let mut groups = SoundGroups::new();
        let mut nearest = SoundGroup::new(1);
        let mut effect = LegacyEffect::with_defaults(LegacyEffectClass::Tremolo);
        effect.priority = 2;
        nearest.effects.push(effect);
        groups.insert(nearest);
        let mut sound_effect = LegacyEffect::with_defaults(LegacyEffectClass::Chorus);
        sound_effect.priority = 7;
        let ordered = groups.ordered_chain_effects(&[sound_effect], Some(1));
        assert_eq!(ordered.len(), 2);
        assert_eq!(ordered[0].0, None);
        assert_eq!(ordered[1].0, Some(1));
    }
}
