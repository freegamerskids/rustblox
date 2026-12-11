//! The visual property channel.
//!
//! `BasePart.Size`, `BasePart.Color` and `Part.Shape` are tagged
//! `NotReplicated` in the reflection database, so the join snapshot does not
//! contain them (application spec section 7.2). The script-observable
//! contract still says a server write reaches clients through a specialised
//! *visual* channel (`net-replication.md` section 3.6.1). The application
//! spec publishes no separate visual packet id; the only post-join property
//! carrier it documents is `ID_REPLIC_PROP` (`0x83/0x03`), which addresses a
//! property by its schema global index.
//!
//! Rustblox therefore:
//!
//! 1. builds the join schema with
//!    [`JoinSchema::from_reflection_with_specialized`] and the names in
//!    [`SPECIALIZED_PROPERTY_NAMES`], so the visual and network-state
//!    properties have global indices;
//! 2. keeps them out of creation records, as section 7.2 requires; and
//! 3. sends server-to-client `0x03` updates on the reliable-ordered chain.
//!
//! This choice is `[INFERENCE]`: the API tags prove that the ordinary path
//! excludes the properties and the script contract proves that some channel
//! carries them, but no public source names a dedicated visual packet.
//!
//! # Ownership and ordering
//!
//! Visual properties are server-authoritative. The channel has no
//! client-to-server form, so a client-local write is never uploaded. Updates
//! for one `(instance, property)` coalesce in a [`VisualQueue`]; the queue
//! keeps the first position and replaces the value, so the receiver applies
//! the last server value and never an intermediate one (spec section 3.7.2).
//! Different properties and instances keep their first-write order.
//!
//! [`JoinSchema::from_reflection_with_specialized`]: crate::roblox::join::JoinSchema::from_reflection_with_specialized

use std::collections::HashMap;

use rbx_reflection::ReflectionDatabase;
use rbx_variant::Variant;

use crate::roblox::join::{JoinError, JoinSchema, NetValueLimits, NetworkValue};
use crate::roblox::messages::Referent;

use super::error::VisualError;
use super::prop;

/// The `0x83` subpacket id of a property update.
pub const ID_REPLIC_PROP: u8 = 0x03;

/// The properties carried by the specialised visual channel.
///
/// `Size` and `Color` are on every `BasePart`; `Shape` is a `Part` property.
/// All three are `NotReplicated` in the compiled-in reflection database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VisualProperty {
    /// `BasePart.Size`, a `Vector3`.
    Size,
    /// `BasePart.Color`, a `Color3`.
    Color,
    /// `Part.Shape`, an enum ordinal.
    Shape,
}

impl VisualProperty {
    /// Every visual property.
    pub const ALL: [Self; 3] = [Self::Size, Self::Color, Self::Shape];

    /// The reflection name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Size => "Size",
            Self::Color => "Color",
            Self::Shape => "Shape",
        }
    }

    /// Resolves a reflection name.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|property| property.name() == name)
    }

    /// Whether `class` declares this property.
    pub fn applies_to(self, class: &str) -> bool {
        match self {
            Self::Size | Self::Color => crate::classes::is_a(class, "BasePart"),
            Self::Shape => crate::classes::is_a(class, "Part"),
        }
    }
}

/// The property names a specialised schema must include.
///
/// This covers the visual channel and the two documented network-state
/// properties of application spec section 12.2. `NetworkOwnerV3` is declared
/// as `SystemAddress`, a type `rbx_variant` cannot store; the specialised
/// schema keeps it as wire type 34 and the network-state codec carries the
/// peer id directly.
pub const SPECIALIZED_PROPERTY_NAMES: &[&str] = &[
    "Size",
    "Color",
    "Shape",
    "NetworkIsSleeping",
    "NetworkOwnerV3",
];

/// Builds a schema with the visual and network-state properties included.
///
/// The plain [`JoinSchema::from_reflection`] omits every `NotReplicated`
/// property. Use this constructor on both peers when the visual channel is
/// enabled.
///
/// # Errors
///
/// Returns the same errors as
/// [`JoinSchema::from_reflection_with_specialized`].
///
/// [`JoinSchema::from_reflection`]: crate::roblox::join::JoinSchema::from_reflection
/// [`JoinSchema::from_reflection_with_specialized`]: crate::roblox::join::JoinSchema::from_reflection_with_specialized
pub fn schema_with_specialized(
    database: &ReflectionDatabase,
    classes: &[&str],
) -> Result<JoinSchema, JoinError> {
    JoinSchema::from_reflection_with_specialized(database, classes, SPECIALIZED_PROPERTY_NAMES)
}

/// One visual property update.
#[derive(Debug, Clone, PartialEq)]
pub struct VisualUpdate {
    /// The instance whose property changes.
    pub referent: Referent,
    /// The specialised property.
    pub property: VisualProperty,
    /// The new live value.
    pub value: Variant,
}

impl VisualUpdate {
    /// Builds an update.
    pub fn new(referent: Referent, property: VisualProperty, value: Variant) -> Self {
        Self {
            referent,
            property,
            value,
        }
    }

    /// The schema global index this update addresses.
    ///
    /// The index is resolved through `class`'s own declaration, so two
    /// classes that declare the same property name with different wire types
    /// address different entries.
    ///
    /// # Errors
    ///
    /// Returns [`VisualError::MissingProperty`] when `class` has no such
    /// property in this schema.
    pub fn global_index(&self, schema: &JoinSchema, class: &str) -> Result<u16, VisualError> {
        let property = schema
            .property(class, self.property.name())
            .ok_or_else(|| VisualError::MissingProperty {
                class: class.to_owned(),
                property: self.property.name(),
            })?;
        schema
            .global_property_index_for_class(class, property.name())
            .ok_or_else(|| VisualError::MissingProperty {
                class: class.to_owned(),
                property: self.property.name(),
            })
    }

    /// Encodes one `0x03` body.
    ///
    /// `class` is the concrete class that declares the property. The value
    /// must be the live type the schema declares (`Vector3`, `Color3` or an
    /// enum ordinal).
    ///
    /// # Errors
    ///
    /// Returns [`VisualError::WrongClass`] for a property the class cannot
    /// carry, [`VisualError::MissingProperty`] for a schema gap and the
    /// [`VisualError::Join`] errors of the value codec.
    pub fn encode_body(
        &self,
        schema: &JoinSchema,
        class: &str,
        limits: &NetValueLimits,
    ) -> Result<Vec<u8>, VisualError> {
        if !self.property.applies_to(class) {
            return Err(VisualError::WrongClass {
                class: class.to_owned(),
                property: self.property.name(),
            });
        }
        let property = schema
            .property(class, self.property.name())
            .ok_or_else(|| VisualError::MissingProperty {
                class: class.to_owned(),
                property: self.property.name(),
            })?;
        let index = self.global_index(schema, class)?;
        let network = NetworkValue::from_variant(&self.value, property.enum_id())?;
        if !network.is_compatible(property.wire_type()) {
            return Err(VisualError::Join(JoinError::TypeMismatch {
                class: class.to_owned(),
                property: self.property.name().to_owned(),
                expected: property.wire_type().tag(),
                found: network.kind_name(),
            }));
        }
        Ok(prop::encode_body(
            self.referent,
            index,
            property.wire_type(),
            &network,
            schema,
            limits,
        )?)
    }

    /// Decodes one `0x03` body that addresses a visual property.
    ///
    /// # Errors
    ///
    /// Returns [`VisualError::NotSpecialized`] when the schema index names a
    /// different property, and the join codec's errors for a malformed body.
    pub fn decode_body(
        schema: &JoinSchema,
        body: &[u8],
        limits: &NetValueLimits,
    ) -> Result<Self, VisualError> {
        Self::from_decoded(schema, prop::decode_body(schema, body, limits)?)
    }

    /// Decodes a run of visual `0x03` bodies from one chain remainder.
    ///
    /// The session delivers a schema-dependent chain item as a remainder; a
    /// sender that put several visual updates in one chain produces one
    /// remainder containing them back to back.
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
        let entry = schema
            .global_property(decoded.index)
            .ok_or(VisualError::InvalidField("global property index"))?;
        let property = VisualProperty::from_name(entry.name())
            .ok_or_else(|| VisualError::NotSpecialized(entry.name().to_owned()))?;
        let declared_by_visual_class = schema
            .class_by_id(entry.class_id())
            .is_some_and(|class| property.applies_to(class.name()));
        if !declared_by_visual_class {
            return Err(VisualError::NotSpecialized(entry.name().to_owned()));
        }
        let value = decoded.value.to_variant()?;
        Ok(Self {
            referent: decoded.referent,
            property,
            value,
        })
    }
}

/// One queued visual update and the class that declared it.
#[derive(Debug, Clone, PartialEq)]
struct QueuedVisual {
    class: String,
    update: VisualUpdate,
}

/// A coalescing server-side visual update queue.
///
/// Pushes for the same `(referent, property)` replace the pending value but
/// keep the queue position. Encoding therefore sends the last value once, in
/// the order the property was first touched.
#[derive(Debug, Clone, Default)]
pub struct VisualQueue {
    entries: Vec<QueuedVisual>,
    positions: HashMap<(Referent, VisualProperty), usize>,
}

impl VisualQueue {
    /// An empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues an update, replacing a pending value for the same key.
    pub fn push(&mut self, class: impl Into<String>, update: VisualUpdate) {
        let key = (update.referent, update.property);
        if let Some(&position) = self.positions.get(&key) {
            self.entries[position].class = class.into();
            self.entries[position].update = update;
            return;
        }
        let position = self.entries.len();
        self.positions.insert(key, position);
        self.entries.push(QueuedVisual {
            class: class.into(),
            update,
        });
    }

    /// The number of distinct pending keys.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when nothing is pending.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drops every pending update.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.positions.clear();
    }

    /// The pending updates in queue order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &VisualUpdate)> {
        self.entries
            .iter()
            .map(|entry| (entry.class.as_str(), &entry.update))
    }

    /// Encodes every pending update as a `0x03` body in queue order.
    ///
    /// # Errors
    ///
    /// Returns the first update's typed encoding error.
    pub fn encode_bodies(
        &self,
        schema: &JoinSchema,
        limits: &NetValueLimits,
    ) -> Result<Vec<Vec<u8>>, VisualError> {
        let mut bodies = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            bodies.push(entry.update.encode_body(schema, &entry.class, limits)?);
        }
        Ok(bodies)
    }
}
