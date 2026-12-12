//! Client-side application of visual property updates.
//!
//! A replica is an ordinary reflection-backed [`rbx_dom::Dom`]. A
//! [`VisualReplica`] holds the wire-referent to local-instance binding and the
//! values it last applied, so a host can tell a replicated write from a local
//! one. Visual properties are server-authoritative: this module has no upload
//! path, and a client-local write is never sent.

use std::collections::HashMap;

use rbx_dom::Dom;
use rbx_variant::{Ref, Variant};

use crate::roblox::join::{JoinSchema, NetValueLimits};
use crate::roblox::messages::Referent;

use super::channel::{VisualProperty, VisualUpdate};
use super::error::VisualError;
use super::referent_to_ref;

/// The client-side visual property state of a replica tree.
#[derive(Debug, Clone)]
pub struct VisualReplica {
    local_peer: u32,
    bindings: HashMap<Referent, Ref>,
    applied: HashMap<(Ref, VisualProperty), Variant>,
}

impl VisualReplica {
    /// A replica that maps server referents by instance id.
    pub fn new(local_peer: u32) -> Self {
        Self {
            local_peer,
            bindings: HashMap::new(),
            applied: HashMap::new(),
        }
    }

    /// Binds a wire referent to a replica the tree allocated locally.
    pub fn bind(&mut self, referent: Referent, reference: Ref) {
        self.bindings.insert(referent, reference);
    }

    /// Resolves a replica reference to its wire referent.
    pub fn referent_for(&self, reference: Ref) -> Option<Referent> {
        self.bindings
            .iter()
            .find_map(|(referent, bound)| (*bound == reference).then_some(*referent))
    }

    /// Resolves a wire referent to a replica reference.
    pub fn resolve(&self, referent: Referent) -> Option<Ref> {
        self.bindings
            .get(&referent)
            .copied()
            .or_else(|| referent_to_ref(referent, self.local_peer))
    }

    /// The value last applied to `reference`'s property.
    pub fn applied(&self, reference: Ref, property: VisualProperty) -> Option<&Variant> {
        self.applied.get(&(reference, property))
    }

    /// Applies one `0x03` body.
    ///
    /// A missing replica is ignored (the per-property rule of
    /// `net-replication.md` section 3.6.1). A value the tree refuses is a
    /// typed [`VisualError::Dom`].
    ///
    /// # Errors
    ///
    /// Returns a codec or replica-write error.
    pub fn apply(
        &mut self,
        dom: &Dom,
        schema: &JoinSchema,
        body: &[u8],
        limits: &NetValueLimits,
    ) -> Result<Option<VisualUpdate>, VisualError> {
        let update = VisualUpdate::decode_body(schema, body, limits)?;
        self.apply_update(dom, update)
    }

    /// Applies a run of `0x03` bodies from one chain remainder.
    ///
    /// # Errors
    ///
    /// Returns the first typed error.
    pub fn apply_chain(
        &mut self,
        dom: &Dom,
        schema: &JoinSchema,
        bytes: &[u8],
        limits: &NetValueLimits,
    ) -> Result<usize, VisualError> {
        let mut applied = 0;
        for update in VisualUpdate::decode_bodies(schema, bytes, limits)? {
            if self.apply_update(dom, update)?.is_some() {
                applied += 1;
            }
        }
        Ok(applied)
    }

    fn apply_update(
        &mut self,
        dom: &Dom,
        update: VisualUpdate,
    ) -> Result<Option<VisualUpdate>, VisualError> {
        let Some(reference) = self.resolve(update.referent) else {
            return Ok(None);
        };
        let Some(instance) = dom.instance(reference) else {
            return Ok(None);
        };
        let class = instance.class_name();
        if !update.property.applies_to(class) {
            return Err(VisualError::WrongClass {
                class: class.to_owned(),
                property: update.property.name(),
            });
        }
        instance.load_property(update.property.name(), update.value.clone())?;
        self.applied
            .insert((reference, update.property), update.value.clone());
        Ok(Some(update))
    }

    /// Applies several `0x03` bodies in wire order.
    ///
    /// # Errors
    ///
    /// Returns the first body's typed error.
    pub fn apply_all(
        &mut self,
        dom: &Dom,
        schema: &JoinSchema,
        bodies: &[Vec<u8>],
        limits: &NetValueLimits,
    ) -> Result<usize, VisualError> {
        let mut applied = 0;
        for body in bodies {
            if self.apply(dom, schema, body, limits)?.is_some() {
                applied += 1;
            }
        }
        Ok(applied)
    }
}
