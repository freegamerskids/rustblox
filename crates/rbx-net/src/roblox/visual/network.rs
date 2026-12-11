//! Network ownership and sleeping state over the specialised property channel.
//!
//! Application spec section 12.2 places `NetworkOwnerV3` (wire type 34,
//! `SystemAddress`) and `NetworkIsSleeping` (wire type 9, `Bool`) on the
//! ordinary property channel. Neither is `NotReplicated`, but
//! `NetworkOwnerV3` has no `rbx_variant` representation, so the plain schema
//! builder drops it. [`schema_with_specialized`] keeps both entries and this
//! module encodes them as `0x03` bodies.
//!
//! `NetworkOwnerV3` carries a peer id. `0` means the server in the
//! application spec's reading; that mapping is `[INFERENCE]`. The sleeping
//! flag is applied to the replica's `NetworkIsSleeping` property; the owner
//! is kept in [`NetworkStateTracker`] because the instance tree cannot store
//! a `SystemAddress` value. The tracker also keeps an explicit
//! [`Referent`]-to-[`Ref`] binding, because a replica's referents are
//! allocated by its own tree and need not equal the sender's instance ids.
//!
//! [`schema_with_specialized`]: super::channel::schema_with_specialized

use std::collections::HashMap;

use rbx_dom::Dom;
use rbx_variant::{Ref, Variant};

use crate::roblox::join::{JoinError, JoinSchema, NetValueLimits, NetworkValue};
use crate::roblox::messages::Referent;

use super::error::VisualError;
use super::prop;
use super::{referent_to_ref, schema_with_specialized};

/// A coalesced network-state value for one assembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkStateUpdate {
    /// The assembly root.
    pub referent: Referent,
    /// The owner peer id, when this update changes it. `0` is the server
    /// (`[INFERENCE]`); `None` leaves the ownership unchanged.
    pub owner: Option<u32>,
    /// The sleeping flag, when this update changes it.
    pub sleeping: Option<bool>,
}

impl NetworkStateUpdate {
    /// Builds an update that changes nothing.
    pub const fn new(referent: Referent) -> Self {
        Self {
            referent,
            owner: None,
            sleeping: None,
        }
    }

    /// Encodes the present fields as `0x03` bodies, owner first.
    ///
    /// # Errors
    ///
    /// Returns [`VisualError::MissingProperty`] when the schema was built
    /// without the network-state properties, and codec errors otherwise.
    pub fn encode_bodies(
        &self,
        schema: &JoinSchema,
        class: &str,
        limits: &NetValueLimits,
    ) -> Result<Vec<Vec<u8>>, VisualError> {
        let mut bodies = Vec::with_capacity(2);
        if let Some(owner) = self.owner {
            let property = schema.property(class, "NetworkOwnerV3").ok_or_else(|| {
                VisualError::MissingProperty {
                    class: class.to_owned(),
                    property: "NetworkOwnerV3",
                }
            })?;
            let index = schema
                .global_property_index(property.name())
                .ok_or_else(|| VisualError::MissingProperty {
                    class: class.to_owned(),
                    property: "NetworkOwnerV3",
                })?;
            bodies.push(prop::encode_body(
                self.referent,
                index,
                property.wire_type(),
                &NetworkValue::SystemAddress(owner),
                schema,
                limits,
            )?);
        }
        if let Some(sleeping) = self.sleeping {
            let property = schema.property(class, "NetworkIsSleeping").ok_or_else(|| {
                VisualError::MissingProperty {
                    class: class.to_owned(),
                    property: "NetworkIsSleeping",
                }
            })?;
            let index = schema
                .global_property_index(property.name())
                .ok_or_else(|| VisualError::MissingProperty {
                    class: class.to_owned(),
                    property: "NetworkIsSleeping",
                })?;
            bodies.push(prop::encode_body(
                self.referent,
                index,
                property.wire_type(),
                &NetworkValue::Bool(sleeping),
                schema,
                limits,
            )?);
        }
        Ok(bodies)
    }

    /// Decodes one `0x03` body that addresses a network-state property.
    ///
    /// # Errors
    ///
    /// Returns [`VisualError::NotSpecialized`] for another property and the
    /// join codec's errors for a malformed body.
    pub fn decode_body(
        schema: &JoinSchema,
        body: &[u8],
        limits: &NetValueLimits,
    ) -> Result<Self, VisualError> {
        Self::from_decoded(schema, prop::decode_body(schema, body, limits)?)
    }

    /// Decodes a run of network-state `0x03` bodies from one chain remainder.
    ///
    /// # Errors
    ///
    /// Returns the first body's typed error.
    pub fn decode_bodies(
        schema: &JoinSchema,
        bytes: &[u8],
        limits: &NetValueLimits,
    ) -> Result<Vec<Self>, VisualError> {
        prop::decode_bodies(schema, bytes, limits)?
            .into_iter()
            .map(|decoded| Self::from_decoded(schema, decoded))
            .collect()
    }

    fn from_decoded(
        schema: &JoinSchema,
        decoded: prop::DecodedProperty,
    ) -> Result<Self, VisualError> {
        let name = schema
            .global_properties()
            .get(usize::from(decoded.index))
            .map(|property| property.name())
            .ok_or(VisualError::InvalidField("global property index"))?;
        match (name, decoded.value) {
            ("NetworkOwnerV3", NetworkValue::SystemAddress(peer)) => Ok(Self {
                referent: decoded.referent,
                owner: Some(peer),
                sleeping: None,
            }),
            ("NetworkIsSleeping", NetworkValue::Bool(sleeping)) => Ok(Self {
                referent: decoded.referent,
                owner: None,
                sleeping: Some(sleeping),
            }),
            (other, _) => Err(VisualError::NotSpecialized(other.to_owned())),
        }
    }
}

/// The client-side owner and sleeping values learned from the channel.
#[derive(Debug, Clone)]
pub struct NetworkStateTracker {
    local_peer: u32,
    bindings: HashMap<Referent, Ref>,
    owners: HashMap<Ref, u32>,
    sleeping: HashMap<Ref, bool>,
}

impl NetworkStateTracker {
    /// A tracker that maps server referents by instance id.
    pub fn new(local_peer: u32) -> Self {
        Self {
            local_peer,
            bindings: HashMap::new(),
            owners: HashMap::new(),
            sleeping: HashMap::new(),
        }
    }

    /// Binds a wire referent to a replica the tree allocated locally.
    pub fn bind(&mut self, referent: Referent, reference: Ref) {
        self.bindings.insert(referent, reference);
    }

    /// Resolves a referent to a replica reference.
    pub fn resolve(&self, referent: Referent) -> Option<Ref> {
        self.bindings
            .get(&referent)
            .copied()
            .or_else(|| referent_to_ref(referent, self.local_peer))
    }

    /// Applies one `0x03` body to `dom` and the tracker.
    ///
    /// The sleeping flag is written with a load-mode property write; the
    /// owner is recorded because `rbx_variant` cannot store a
    /// `SystemAddress`. A missing replica is ignored, matching the
    /// per-property rule of `net-replication.md` section 3.6.1.
    ///
    /// # Errors
    ///
    /// Returns [`VisualError::Dom`] when the replica refuses the sleeping
    /// write and the join codec's errors for a malformed body.
    pub fn apply(
        &mut self,
        dom: &Dom,
        schema: &JoinSchema,
        body: &[u8],
        limits: &NetValueLimits,
    ) -> Result<Option<Referent>, VisualError> {
        let update = NetworkStateUpdate::decode_body(schema, body, limits)?;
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
        for update in NetworkStateUpdate::decode_bodies(schema, bytes, limits)? {
            if self.apply_update(dom, update)?.is_some() {
                applied += 1;
            }
        }
        Ok(applied)
    }

    fn apply_update(
        &mut self,
        dom: &Dom,
        update: NetworkStateUpdate,
    ) -> Result<Option<Referent>, VisualError> {
        let Some(reference) = self.resolve(update.referent) else {
            return Ok(None);
        };
        if let Some(owner) = update.owner {
            self.owners.insert(reference, owner);
        }
        if let Some(sleeping) = update.sleeping {
            let Some(instance) = dom.instance(reference) else {
                return Ok(None);
            };
            instance.load_property("NetworkIsSleeping", Variant::Bool(sleeping))?;
            self.sleeping.insert(reference, sleeping);
        }
        Ok(Some(update.referent))
    }

    /// The owner peer last seen for `reference`.
    pub fn owner(&self, reference: Ref) -> Option<u32> {
        self.owners.get(&reference).copied()
    }

    /// The sleeping flag last seen for `reference`.
    pub fn sleeping(&self, reference: Ref) -> Option<bool> {
        self.sleeping.get(&reference).copied()
    }

    /// Forgets one instance, for example when it is destroyed.
    pub fn remove(&mut self, reference: Ref) {
        self.owners.remove(&reference);
        self.sleeping.remove(&reference);
    }
}

/// Builds a schema that includes the network-state properties.
///
/// This is the same constructor the visual channel uses.
///
/// # Errors
///
/// Returns the same errors as
/// [`JoinSchema::from_reflection_with_specialized`].
///
/// [`JoinSchema::from_reflection_with_specialized`]: crate::roblox::join::JoinSchema::from_reflection_with_specialized
pub fn network_state_schema(
    database: &rbx_reflection::ReflectionDatabase,
    classes: &[&str],
) -> Result<JoinSchema, JoinError> {
    schema_with_specialized(database, classes)
}
