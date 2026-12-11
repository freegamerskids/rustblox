//! Instance creation records, the `0x0B` join body and `Tree` conversion.
//!
//! A join snapshot is a count of creation records in one zstd frame. Each
//! record is a self referent, a little-endian class id, the
//! `deleteOnDisconnect` byte, one property round terminated by `0xFF`, and the
//! parent referent. Deferred shared-string resolutions follow all records.
//!
//! [`JoinInstance::encode_incremental`] writes the same record with the
//! two-round layout of section 7.2: string-family, instance, content and
//! system-address properties go in the first round, every other type in the
//! second. It is the layout a `0x02` `ID_REPLIC_NEW_INSTANCE` uses.

use std::collections::{BTreeMap, HashMap, HashSet};

use rbx_dom::{Dom, Instance};
use rbx_formats::Tree;
use rbx_formats::dom::{ImportReport, tree_to_dom};
use rbx_raknet::wire::{Reader, Writer};
use rbx_variant::{Content, ContentId, Variant, VariantType};

use super::value::{
    DeferredStrings, NetworkValue, StringCache, ValueDecoder, ValueEncoder, ValueMode, WireType,
    decode_value, encode_value, referent_to_ref, resolve_value,
};
use super::{JoinError, JoinSchema, NetValueLimits};
use crate::roblox::messages::Referent;

/// The `0x0B` join-data subpacket id.
pub const ID_REPLIC_JOIN_DATA: u8 = 0x0B;

/// The property-round terminator.
const PROPERTY_END: u8 = 0xFF;

/// One instance creation record with live property values.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinInstance {
    /// The instance's wire referent; never null in a record.
    pub referent: Referent,
    /// The class name the schema resolves the wire class id to.
    pub class: String,
    /// The `deleteOnDisconnect` flag.
    pub delete_on_disconnect: bool,
    /// The initial property state, by canonical property name.
    pub properties: BTreeMap<String, Variant>,
    /// The parent record's referent; null means a DataModel root.
    pub parent: Referent,
}

impl JoinInstance {
    /// Builds a record.
    pub fn new(referent: Referent, class: impl Into<String>, parent: Referent) -> Self {
        Self {
            referent,
            class: class.into(),
            delete_on_disconnect: false,
            properties: BTreeMap::new(),
            parent,
        }
    }

    /// Encodes one record with the join-data single-round layout.
    ///
    /// The caller writes deferred resolutions after all records.
    fn encode_join(
        &self,
        schema: &JoinSchema,
        limits: &NetValueLimits,
        peer: u32,
        deferred: &mut DeferredStrings,
        writer: &mut Writer,
    ) -> Result<(), JoinError> {
        if self.referent.is_null() || self.referent.peer == 0 {
            return Err(JoinError::InvalidReferent);
        }
        let class = schema
            .class(&self.class)
            .ok_or_else(|| JoinError::UnknownClass(self.class.clone()))?;
        let class_id = schema
            .class_id(&self.class)
            .ok_or_else(|| JoinError::UnknownClass(self.class.clone()))?;
        self.referent.encode(writer);
        writer
            .u16_le(class_id)
            .u8(u8::from(self.delete_on_disconnect));
        let mut encoder = ValueEncoder {
            schema,
            limits,
            mode: ValueMode::Join,
            deferred,
            strings: None,
            depth: 0,
        };
        for (index, property) in class.properties().iter().enumerate() {
            let Some(value) = self.properties.get(property.name()) else {
                continue;
            };
            // A creation record is class-relative: the class's own
            // declaration selects the wire type, never the global name slot.
            let mut network = NetworkValue::from_variant(value, property.enum_id())
                .map_err(|error| error.at_property(&self.class, property.name()))?;
            apply_peer(&mut network, peer)?;
            if !network.is_compatible(property.wire_type()) {
                return Err(JoinError::TypeMismatch {
                    class: self.class.clone(),
                    property: property.name().to_owned(),
                    expected: property.wire_type().tag(),
                    found: network.kind_name(),
                });
            }
            writer.u8(index as u8);
            encode_value(&network, property.wire_type(), writer, &mut encoder)
                .map_err(|error| error.at_property(&self.class, property.name()))?;
        }
        writer.u8(PROPERTY_END);
        self.parent.encode(writer);
        Ok(())
    }

    /// Encodes this record with the two-round incremental layout.
    ///
    /// First-round property types are `String`, `ProtectedString0`,
    /// `ProtectedString3`, `Instance`, `Content`, `SystemAddress` and
    /// `LuauString`; every other type is second-round. Strings use `cache`,
    /// and shared strings register themselves in `deferred`. Resolution
    /// records for newly inserted shared strings are appended after the
    /// record.
    ///
    /// # Errors
    ///
    /// Returns a typed error for an unknown class, a value that does not fit
    /// the declared property type, or a limit breach.
    pub fn encode_incremental(
        &self,
        schema: &JoinSchema,
        limits: &NetValueLimits,
        cache: &mut StringCache,
        deferred: &mut DeferredStrings,
    ) -> Result<Vec<u8>, JoinError> {
        if self.referent.is_null() {
            return Err(JoinError::InvalidReferent);
        }
        let class = schema
            .class(&self.class)
            .ok_or_else(|| JoinError::UnknownClass(self.class.clone()))?;
        let class_id = schema
            .class_id(&self.class)
            .ok_or_else(|| JoinError::UnknownClass(self.class.clone()))?;
        let mut writer = Writer::new();
        self.referent.encode(&mut writer);
        writer
            .u16_le(class_id)
            .u8(u8::from(self.delete_on_disconnect));
        let mut encoder = ValueEncoder {
            schema,
            limits,
            mode: ValueMode::Incremental,
            deferred,
            strings: Some(cache),
            depth: 0,
        };
        for first_round in [true, false] {
            for property in class.properties() {
                if is_first_round(property.wire_type()) != first_round {
                    continue;
                }
                let Some(value) = self.properties.get(property.name()) else {
                    continue;
                };
                let mut network = NetworkValue::from_variant(value, property.enum_id())
                    .map_err(|error| error.at_property(&self.class, property.name()))?;
                apply_peer(&mut network, self.referent.peer)?;
                let index = class
                    .local_property_index(property.name())
                    .expect("class property has a local index");
                writer.u8(index);
                encode_value(&network, property.wire_type(), &mut writer, &mut encoder)
                    .map_err(|error| error.at_property(&self.class, property.name()))?;
            }
            writer.u8(PROPERTY_END);
        }
        self.parent.encode(&mut writer);
        write_resolutions(&mut writer, limits, &mut *encoder.deferred)?;
        Ok(writer.into_inner())
    }

    /// Decodes one record with the two-round incremental layout.
    ///
    /// The reader must end after the trailing resolution records.
    ///
    /// # Errors
    ///
    /// Returns a typed error for an unknown class or property, truncation,
    /// an unsupported value or a limit breach.
    pub fn decode_incremental(
        schema: &JoinSchema,
        limits: &NetValueLimits,
        cache: &mut StringCache,
        deferred: &mut DeferredStrings,
        reader: &mut Reader<'_>,
    ) -> Result<Self, JoinError> {
        let mut decoder = ValueDecoder {
            schema,
            limits,
            mode: ValueMode::Incremental,
            deferred,
            strings: Some(cache),
            depth: 0,
        };
        let raw = decode_record(schema, limits, reader, &mut decoder, false)?;
        read_resolutions(reader, limits, &mut *decoder.deferred)?;
        let peer = if raw.referent.is_null() {
            0
        } else {
            raw.referent.peer
        };
        raw.finish(peer, decoder.deferred)
    }
}

/// A join snapshot: one or more `0x0B` batches, in wire order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JoinData {
    /// The server peer namespace the snapshot was built for.
    pub peer_id: u32,
    /// Creation records in wire order, parents before children.
    pub instances: Vec<JoinInstance>,
}

impl JoinData {
    /// Builds an empty snapshot for `peer_id`.
    pub fn new(peer_id: u32) -> Self {
        Self {
            peer_id,
            instances: Vec::new(),
        }
    }

    /// Number of records.
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    /// True when there are no records.
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// The records with a null parent, in wire order.
    pub fn roots(&self) -> Vec<Referent> {
        self.instances
            .iter()
            .filter(|instance| instance.parent.is_null())
            .map(|instance| instance.referent)
            .collect()
    }

    /// Encodes every record into one `0x0B` item body.
    ///
    /// An empty snapshot encodes as the four-byte zero count.
    ///
    /// # Errors
    ///
    /// Returns a typed encode, limit or unsupported-value error.
    pub fn encode(
        &self,
        schema: &JoinSchema,
        limits: &NetValueLimits,
    ) -> Result<Vec<u8>, JoinError> {
        encode_body(&self.instances, schema, limits)
    }

    /// Encodes the snapshot as one or more `0x0B` item bodies, each at most
    /// `max_body` bytes.
    ///
    /// Each batch is self-contained: its own header, frame and deferred-string
    /// resolutions. A single record larger than `max_body` is a limit error.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`JoinData::encode`], plus
    /// [`JoinError::LimitExceeded`] when one record cannot fit.
    pub fn encode_batches(
        &self,
        schema: &JoinSchema,
        limits: &NetValueLimits,
        max_body: usize,
    ) -> Result<Vec<Vec<u8>>, JoinError> {
        if self.instances.is_empty() {
            return Ok(vec![vec![0, 0, 0, 0]]);
        }
        let mut batches = Vec::new();
        let mut start = 0;
        while start < self.instances.len() {
            let single = encode_body(&self.instances[start..start + 1], schema, limits)?;
            if single.len() > max_body {
                return Err(JoinError::limit("join data batch", max_body));
            }
            let mut end = start + 1;
            let mut best = single;
            let mut candidate = end + 1;
            while candidate <= self.instances.len() {
                let body = encode_body(&self.instances[start..candidate], schema, limits)?;
                if body.len() <= max_body {
                    end = candidate;
                    best = body;
                    candidate += (candidate - start).max(1);
                } else {
                    // Binary-search between the last fitting size and this
                    // one instead of re-encoding every intermediate size.
                    let mut low = end;
                    let mut high = candidate;
                    while low + 1 < high {
                        let middle = low + (high - low) / 2;
                        let body = encode_body(&self.instances[start..middle], schema, limits)?;
                        if body.len() <= max_body {
                            low = middle;
                            best = body;
                        } else {
                            high = middle;
                        }
                    }
                    end = low;
                    break;
                }
            }
            batches.push(best);
            start = end;
        }
        Ok(batches)
    }

    /// Decodes one `0x0B` item body.
    ///
    /// # Errors
    ///
    /// Returns a typed error for a bad header, a decompression failure, an
    /// unknown class or property, truncation, an unresolved shared string or a
    /// limit breach.
    pub fn decode(
        schema: &JoinSchema,
        body: &[u8],
        limits: &NetValueLimits,
    ) -> Result<Self, JoinError> {
        let mut deferred = DeferredStrings::new();
        let instances = decode_body(body, schema, limits, &mut deferred)?;
        Ok(Self {
            peer_id: derived_peer(&instances),
            instances,
        })
    }

    /// Decodes batches in order, sharing one deferred-string cache.
    ///
    /// # Errors
    ///
    /// Returns the first body's typed error.
    pub fn decode_many(
        schema: &JoinSchema,
        bodies: &[Vec<u8>],
        limits: &NetValueLimits,
    ) -> Result<Self, JoinError> {
        let mut deferred = DeferredStrings::new();
        let mut instances = Vec::new();
        for body in bodies {
            instances.extend(decode_body(body, schema, limits, &mut deferred)?);
        }
        Ok(Self {
            peer_id: derived_peer(&instances),
            instances,
        })
    }

    /// Builds a snapshot from a serialized tree.
    ///
    /// Records are emitted in root order and depth-first child order, so
    /// parents precede children. Every item must be reachable from a root.
    /// Properties absent from the schema's class list are not replicated and
    /// are omitted; a present property with no wire form is an error.
    ///
    /// # Errors
    ///
    /// Returns [`JoinError::InvalidReferent`] for a zero or oversized
    /// referent, [`JoinError::UnknownClass`], [`JoinError::MissingItem`],
    /// [`JoinError::OrphanItem`] or an unsupported-value error.
    pub fn from_tree(
        tree: &Tree,
        schema: &JoinSchema,
        peer_id: u32,
        limits: &NetValueLimits,
    ) -> Result<Self, JoinError> {
        if peer_id == 0 {
            return Err(JoinError::InvalidReferent);
        }
        let mut instances = Vec::new();
        let mut seen = HashSet::new();
        let mut stack: Vec<(rbx_variant::Ref, Option<rbx_variant::Ref>)> = tree
            .roots
            .iter()
            .rev()
            .map(|referent| (*referent, None))
            .collect();
        while let Some((referent, parent)) = stack.pop() {
            if !seen.insert(referent) {
                return Err(JoinError::DuplicateReferent(referent_of(
                    referent, peer_id,
                )?));
            }
            let item = tree.items.get(&referent).ok_or_else(|| {
                JoinError::MissingItem(referent_of(referent, peer_id).unwrap_or_default())
            })?;
            if instances.len() >= limits.max_instances {
                return Err(JoinError::limit("join instances", limits.max_instances));
            }
            let class = schema
                .class(&item.class)
                .ok_or_else(|| JoinError::UnknownClass(item.class.clone()))?;
            let mut properties = BTreeMap::new();
            for (name, value) in &item.properties {
                let Some(property) = class.property(name) else {
                    // Not part of the replicated class surface.
                    continue;
                };
                // Section 7.2: a creation set carries only the ordinary
                // replicated surface. A specialised channel (visual, physics,
                // network state) carries a `NotReplicated` property after the
                // join, so it must not be duplicated here even when the
                // schema provides a global index for it.
                if rbx_reflection::database()
                    .property(&item.class, name)
                    .is_some_and(|descriptor| {
                        descriptor.has_tag(rbx_reflection::PropertyTag::NotReplicated)
                    })
                {
                    continue;
                }
                let network = NetworkValue::from_variant(value, property.enum_id())
                    .map_err(|error| error.at_property(&item.class, name))?;
                if !network.is_compatible(property.wire_type()) {
                    return Err(JoinError::TypeMismatch {
                        class: item.class.clone(),
                        property: name.clone(),
                        expected: property.wire_type().tag(),
                        found: network.kind_name(),
                    });
                }
                properties.insert(name.clone(), value.clone());
            }
            let parent = match parent {
                Some(parent) => referent_of(parent, peer_id)?,
                None => Referent::NULL,
            };
            instances.push(JoinInstance {
                referent: referent_of(referent, peer_id)?,
                class: item.class.clone(),
                delete_on_disconnect: false,
                properties,
                parent,
            });
            for child in item.children.iter().rev() {
                stack.push((*child, Some(referent)));
            }
        }
        if seen.len() != tree.items.len()
            && let Some(orphan) = tree
                .items
                .keys()
                .find(|referent| !seen.contains(referent))
                .copied()
        {
            return Err(JoinError::OrphanItem(referent_of(orphan, peer_id)?));
        }
        Ok(Self { peer_id, instances })
    }

    /// Converts the snapshot into a serialized tree.
    ///
    /// Records with a null parent, or whose parent is outside the snapshot,
    /// become roots in wire order. Referents map to [`Ref`](rbx_variant::Ref)
    /// values by instance id when they belong to `peer_id`; other namespaces
    /// are packed into the high 32 bits.
    ///
    /// # Errors
    ///
    /// Returns a duplicate-referent or parent-cycle error.
    pub fn to_tree(&self) -> Result<Tree, JoinError> {
        let local_peer = if self.peer_id == 0 {
            derived_peer(&self.instances)
        } else {
            self.peer_id
        };
        let mut tree = Tree::default();
        let mut children: HashMap<rbx_variant::Ref, Vec<rbx_variant::Ref>> = HashMap::new();
        let mut parents: HashMap<rbx_variant::Ref, Option<rbx_variant::Ref>> = HashMap::new();
        for instance in &self.instances {
            let referent =
                referent_to_ref(instance.referent, local_peer).ok_or(JoinError::InvalidReferent)?;
            if tree.items.contains_key(&referent) {
                return Err(JoinError::DuplicateReferent(instance.referent));
            }
            let parent = referent_to_ref(instance.parent, local_peer);
            if let Some(parent) = parent {
                children.entry(parent).or_default().push(referent);
            }
            parents.insert(referent, parent);
            tree.items.insert(
                referent,
                rbx_formats::Item {
                    referent,
                    class: instance.class.clone(),
                    properties: instance.properties.clone(),
                    children: Vec::new(),
                    parent,
                },
            );
        }
        for (parent, list) in &children {
            if let Some(item) = tree.items.get_mut(parent) {
                item.children = list.clone();
            }
        }
        for instance in &self.instances {
            let referent =
                referent_to_ref(instance.referent, local_peer).ok_or(JoinError::InvalidReferent)?;
            let parent = parents.get(&referent).copied().flatten();
            if parent.is_none_or(|parent| !tree.items.contains_key(&parent)) {
                tree.roots.push(referent);
            }
        }
        detect_cycles(&tree)?;
        Ok(tree)
    }

    /// Builds the live instance tree with the existing `rbx-formats`
    /// `Tree`-to-dom bridge.
    ///
    /// # Errors
    ///
    /// Returns [`JoinError`] from [`JoinData::to_tree`]; the import itself
    /// reports per-instance decisions through [`ImportReport`].
    pub fn import_into(
        &self,
        dom: &Dom,
        parent: Option<&Instance>,
    ) -> Result<ImportReport, JoinError> {
        let tree = self.to_tree()?;
        Ok(tree_to_dom(&tree, dom, parent))
    }
}

/// Imports a serialized tree into a live tree through the `rbx-formats` bridge.
pub fn import_tree(tree: &Tree, dom: &Dom, parent: Option<&Instance>) -> ImportReport {
    tree_to_dom(tree, dom, parent)
}

impl JoinError {
    /// Fills in a value error's class and property when it came from a
    /// context-free conversion.
    pub(crate) fn at_property(mut self, class: &str, property: &str) -> Self {
        match &mut self {
            Self::UnsupportedValue {
                class: slot_class,
                property: slot_property,
                ..
            } => {
                if slot_class.is_empty() {
                    *slot_class = class.to_owned();
                }
                if slot_property.is_empty() {
                    *slot_property = property.to_owned();
                }
            }
            Self::TypeMismatch {
                class: slot_class,
                property: slot_property,
                ..
            } => {
                if slot_class.is_empty() {
                    *slot_class = class.to_owned();
                }
                if slot_property.is_empty() {
                    *slot_property = property.to_owned();
                }
            }
            _ => {}
        }
        self
    }
}

fn apply_peer(network: &mut NetworkValue, peer: u32) -> Result<(), JoinError> {
    if peer == 0 {
        return Err(JoinError::InvalidReferent);
    }
    match network {
        NetworkValue::Reference(referent) => {
            if !referent.is_null() {
                referent.peer = peer;
            }
        }
        NetworkValue::Tuple(elements) | NetworkValue::Array(elements) => {
            for element in elements {
                apply_peer(element, peer)?;
            }
        }
        NetworkValue::Dictionary(entries) | NetworkValue::Map(entries) => {
            for (_, element) in entries {
                apply_peer(element, peer)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn is_first_round(wire_type: WireType) -> bool {
    matches!(
        wire_type,
        WireType::STRING
            | WireType::PROTECTED_STRING0
            | WireType::PROTECTED_STRING3
            | WireType::INSTANCE
            | WireType::CONTENT
            | WireType::SYSTEM_ADDRESS
            | WireType::LUAU_STRING
    )
}

fn referent_of(referent: rbx_variant::Ref, peer_id: u32) -> Result<Referent, JoinError> {
    let instance = u32::try_from(referent.get()).map_err(|_| JoinError::InvalidReferent)?;
    if instance == 0 {
        return Err(JoinError::InvalidReferent);
    }
    Ok(Referent {
        peer: peer_id,
        instance,
    })
}

/// Restores the live value type the reflection database declares when the
/// wire tag is less specific than the property declaration.
///
/// `Content` on the wire covers both `Content` and `ContentId`, and
/// `SharedString` covers both a blob and a tag list. The schema carries only
/// the wire tag, so the name is resolved through the same reflection database
/// the tree uses.
fn coerce_variant(class: &str, property: &str, value: Variant) -> Variant {
    let Some(descriptor) = rbx_reflection::database().property(class, property) else {
        return value;
    };
    let rbx_reflection::PropertyValueType::Variant(declared) = descriptor.value_type else {
        return value;
    };
    match (declared, value) {
        (VariantType::ContentId, Variant::Content(content)) => {
            let uri = match content {
                Content::None => String::new(),
                Content::Uri(uri) => uri,
                Content::Object(_) => return Variant::Content(content),
            };
            Variant::ContentId(ContentId(uri))
        }
        (VariantType::Tags, Variant::SharedString(bytes)) => {
            match super::value::decode_tags(bytes.as_bytes()) {
                Ok(tags) => Variant::Tags(rbx_variant::Tags(tags)),
                Err(_) => Variant::SharedString(bytes),
            }
        }
        (_, value) => value,
    }
}

fn derived_peer(instances: &[JoinInstance]) -> u32 {
    instances
        .iter()
        .find(|instance| !instance.referent.is_null())
        .map(|instance| instance.referent.peer)
        .unwrap_or(0)
}

/// Every node is reachable from a root in a valid forest. A non-root node
/// whose parent is inside the tree is reachable exactly when no parent cycle
/// keeps it out of every root's subtree.
fn detect_cycles(tree: &Tree) -> Result<(), JoinError> {
    let mut visited = HashSet::new();
    let mut stack: Vec<rbx_variant::Ref> = tree.roots.clone();
    while let Some(referent) = stack.pop() {
        if !visited.insert(referent) {
            continue;
        }
        if let Some(item) = tree.items.get(&referent) {
            stack.extend(item.children.iter().copied());
        }
    }
    if visited.len() == tree.items.len() {
        return Ok(());
    }
    let Some(unreachable) = tree
        .items
        .keys()
        .find(|referent| !visited.contains(referent))
        .copied()
    else {
        return Ok(());
    };
    Err(JoinError::Cycle(Referent {
        peer: 1,
        instance: u32::try_from(unreachable.get()).unwrap_or(0),
    }))
}

fn encode_body(
    instances: &[JoinInstance],
    schema: &JoinSchema,
    limits: &NetValueLimits,
) -> Result<Vec<u8>, JoinError> {
    if instances.is_empty() {
        return Ok(vec![0, 0, 0, 0]);
    }
    if instances.len() > limits.max_instances {
        return Err(JoinError::limit("join instances", limits.max_instances));
    }
    let count = u32::try_from(instances.len())
        .map_err(|_| JoinError::limit("join instances", u32::MAX as usize))?;
    let mut deferred = DeferredStrings::new();
    let mut stream = Writer::new();
    for instance in instances {
        instance.encode_join(
            schema,
            limits,
            instance.referent.peer,
            &mut deferred,
            &mut stream,
        )?;
    }
    write_resolutions(&mut stream, limits, &mut deferred)?;
    let stream = stream.into_inner();
    if stream.len() > limits.max_decompressed_bytes {
        return Err(JoinError::limit(
            "decompressed join data",
            limits.max_decompressed_bytes,
        ));
    }
    let decompressed_length = u32::try_from(stream.len())
        .map_err(|_| JoinError::limit("decompressed join data", u32::MAX as usize))?;
    let compressed = ruzstd::encoding::compress_to_vec(
        stream.as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    if compressed.len() > limits.max_compressed_bytes {
        return Err(JoinError::limit(
            "compressed join data",
            limits.max_compressed_bytes,
        ));
    }
    let compressed_length = u32::try_from(compressed.len())
        .map_err(|_| JoinError::limit("compressed join data", u32::MAX as usize))?;
    let mut body = Vec::with_capacity(12 + compressed.len());
    body.extend_from_slice(&count.to_be_bytes());
    body.extend_from_slice(&compressed_length.to_be_bytes());
    body.extend_from_slice(&decompressed_length.to_be_bytes());
    body.extend_from_slice(&compressed);
    Ok(body)
}

fn decode_body(
    body: &[u8],
    schema: &JoinSchema,
    limits: &NetValueLimits,
    deferred: &mut DeferredStrings,
) -> Result<Vec<JoinInstance>, JoinError> {
    let mut reader = Reader::new(body);
    let count = reader.u32_be()? as usize;
    if count == 0 {
        if !reader.is_empty() {
            return Err(JoinError::TrailingBytes {
                remaining: reader.remaining(),
            });
        }
        return Ok(Vec::new());
    }
    if count > limits.max_instances {
        return Err(JoinError::limit("join instances", limits.max_instances));
    }
    let compressed_length = reader.u32_be()? as usize;
    let decompressed_length = reader.u32_be()? as usize;
    if decompressed_length > limits.max_decompressed_bytes {
        return Err(JoinError::limit(
            "decompressed join data",
            limits.max_decompressed_bytes,
        ));
    }
    let payload = if compressed_length == 0 {
        if decompressed_length > reader.remaining() {
            return Err(JoinError::truncated(
                decompressed_length,
                reader.remaining(),
            ));
        }
        reader.bytes(decompressed_length)?.to_vec()
    } else {
        if compressed_length > limits.max_compressed_bytes {
            return Err(JoinError::limit(
                "compressed join data",
                limits.max_compressed_bytes,
            ));
        }
        if compressed_length > reader.remaining() {
            return Err(JoinError::truncated(compressed_length, reader.remaining()));
        }
        let payload = reader.bytes(compressed_length)?;
        rbx_raknet::roblox::decompress_zstd(
            payload,
            decompressed_length,
            limits.max_decompressed_bytes,
        )
        .map_err(JoinError::from)?
    };
    if !reader.is_empty() {
        return Err(JoinError::TrailingBytes {
            remaining: reader.remaining(),
        });
    }
    let mut stream = Reader::new(&payload);
    let mut raw = Vec::with_capacity(count.min(64));
    {
        let mut decoder = ValueDecoder {
            schema,
            limits,
            mode: ValueMode::Join,
            deferred,
            strings: None,
            depth: 0,
        };
        for _ in 0..count {
            raw.push(decode_record(
                schema,
                limits,
                &mut stream,
                &mut decoder,
                true,
            )?);
        }
    }
    read_resolutions(&mut stream, limits, deferred)?;
    let peer = raw
        .iter()
        .find(|instance| !instance.referent.is_null())
        .map(|instance| instance.referent.peer)
        .unwrap_or(0);
    raw.into_iter()
        .map(|instance| instance.finish(peer, deferred))
        .collect()
}

struct RawInstance {
    referent: Referent,
    class: String,
    delete_on_disconnect: bool,
    properties: BTreeMap<String, NetworkValue>,
    parent: Referent,
}

impl RawInstance {
    fn finish(self, peer: u32, deferred: &DeferredStrings) -> Result<JoinInstance, JoinError> {
        let mut properties = BTreeMap::new();
        for (name, value) in self.properties {
            let value = resolve_value(value, deferred)?;
            let value = value.to_variant_with_peer(peer)?;
            properties.insert(name.clone(), coerce_variant(&self.class, &name, value));
        }
        Ok(JoinInstance {
            referent: self.referent,
            class: self.class,
            delete_on_disconnect: self.delete_on_disconnect,
            properties,
            parent: self.parent,
        })
    }
}

fn decode_record(
    schema: &JoinSchema,
    limits: &NetValueLimits,
    reader: &mut Reader<'_>,
    decoder: &mut ValueDecoder<'_>,
    join: bool,
) -> Result<RawInstance, JoinError> {
    let referent = Referent::decode(reader).map_err(JoinError::from)?;
    if referent.is_null() {
        return Err(JoinError::InvalidReferent);
    }
    let class_id = reader.u16_le()?;
    let class = schema
        .class_by_id(class_id)
        .ok_or(JoinError::UnknownClassId(class_id))?;
    let delete_on_disconnect = reader.u8()? != 0;
    let mut properties = BTreeMap::new();
    let rounds = if join { 1 } else { 2 };
    for _ in 0..rounds {
        let mut count = 0usize;
        loop {
            let index = reader.u8()?;
            if index == PROPERTY_END {
                break;
            }
            count += 1;
            if count > limits.max_properties {
                return Err(JoinError::limit("record properties", limits.max_properties));
            }
            let property =
                class
                    .property_by_local_index(index)
                    .ok_or_else(|| JoinError::UnknownProperty {
                        class: class.name().to_owned(),
                        index,
                    })?;
            if properties.contains_key(property.name()) {
                return Err(JoinError::InvalidField("duplicate property in record"));
            }
            // The class declaration, not a global name slot, supplies the
            // type: two classes may use one name with different wire types.
            let mut value = decode_value(property.wire_type(), reader, decoder)
                .map_err(|error| error.at_property(class.name(), property.name()))?;
            if property.wire_type() == WireType::ENUM
                && let NetworkValue::Enum { enum_id, .. } = &mut value
            {
                *enum_id = property.enum_id();
            }
            properties.insert(property.name().to_owned(), value);
        }
    }
    let parent = Referent::decode(reader).map_err(JoinError::from)?;
    Ok(RawInstance {
        referent,
        class: class.name().to_owned(),
        delete_on_disconnect,
        properties,
        parent,
    })
}

fn write_resolutions(
    writer: &mut Writer,
    limits: &NetValueLimits,
    deferred: &mut DeferredStrings,
) -> Result<(), JoinError> {
    for (digest, bytes) in deferred.pending() {
        writer.bytes(digest).u8(0);
        if bytes.len() > limits.max_string_bytes {
            return Err(JoinError::limit("deferred string", limits.max_string_bytes));
        }
        writer.var_uint(bytes.len() as u64).bytes(bytes);
    }
    deferred.mark_flushed();
    Ok(())
}

fn read_resolutions(
    reader: &mut Reader<'_>,
    limits: &NetValueLimits,
    deferred: &mut DeferredStrings,
) -> Result<(), JoinError> {
    while !reader.is_empty() {
        let mut digest = [0u8; 16];
        digest.copy_from_slice(reader.bytes(16)?);
        match reader.u8()? {
            0 => {
                let bytes = reader.var_string(limits.max_string_bytes)?.to_vec();
                deferred.resolve(digest, bytes)?;
            }
            1 => {
                if deferred.get(&digest).is_none() {
                    return Err(JoinError::UnresolvedSharedString(digest));
                }
            }
            _ => return Err(JoinError::InvalidField("deferred-string format")),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roblox::join::value::WireType;
    use crate::roblox::join::{SchemaClass, SchemaProperty};

    fn folder_schema() -> JoinSchema {
        JoinSchema::new(vec![
            SchemaClass::new("A"),
            SchemaClass::new("B"),
            SchemaClass::new("C"),
            SchemaClass::new("Folder"),
        ])
        .unwrap()
    }

    fn part_schema() -> JoinSchema {
        JoinSchema::new(vec![
            SchemaClass::new("Instance")
                .with_properties(vec![SchemaProperty::new("Name", WireType::STRING)]),
            SchemaClass::new("Part").with_properties(vec![
                SchemaProperty::new("Anchored", WireType::BOOL),
                SchemaProperty::new("Name", WireType::STRING),
                SchemaProperty::new("CFrame", WireType::SIMPLE_CFRAME),
            ]),
        ])
        .unwrap()
    }

    #[test]
    fn creation_record_round_trips() {
        let schema = part_schema();
        let mut record = JoinInstance::new(
            Referent {
                peer: 1,
                instance: 42,
            },
            "Part",
            Referent {
                peer: 1,
                instance: 7,
            },
        );
        record
            .properties
            .insert("Name".to_owned(), Variant::String("Part".to_owned()));
        record
            .properties
            .insert("Anchored".to_owned(), Variant::Bool(true));
        record.properties.insert(
            "CFrame".to_owned(),
            Variant::CFrame(rbx_math::CFrame::new(1.0, 2.0, 3.0)),
        );
        let mut cache = StringCache::new();
        let mut deferred = DeferredStrings::new();
        let bytes = record
            .encode_incremental(&schema, &NetValueLimits::DEFAULT, &mut cache, &mut deferred)
            .unwrap();
        let mut cache = StringCache::new();
        let mut deferred = DeferredStrings::new();
        let mut reader = Reader::new(&bytes);
        let decoded = JoinInstance::decode_incremental(
            &schema,
            &NetValueLimits::DEFAULT,
            &mut cache,
            &mut deferred,
            &mut reader,
        )
        .unwrap();
        assert_eq!(decoded, record);
    }

    #[test]
    fn same_property_name_uses_each_class_declaration() {
        let schema = JoinSchema::new(vec![
            SchemaClass::new("Other")
                .with_properties(vec![SchemaProperty::new("Color", WireType::BRICK_COLOR)]),
            SchemaClass::new("Part").with_properties(vec![
                SchemaProperty::new("Color", WireType::COLOR3),
                SchemaProperty::new("Shape", WireType::COLOR3UINT8),
            ]),
        ])
        .unwrap();
        let mut data = JoinData::new(1);
        let mut other = JoinInstance::new(
            Referent {
                peer: 1,
                instance: 10,
            },
            "Other",
            Referent::NULL,
        );
        other.properties.insert(
            "Color".to_owned(),
            Variant::BrickColor(rbx_math::BrickColor::from_number(1)),
        );
        let mut part = JoinInstance::new(
            Referent {
                peer: 1,
                instance: 11,
            },
            "Part",
            Referent::NULL,
        );
        part.properties.insert(
            "Color".to_owned(),
            Variant::Color3(rbx_math::Color3::new(0.25, 0.5, 0.75)),
        );
        part.properties.insert(
            "Shape".to_owned(),
            Variant::Color3uint8(rbx_variant::Color3uint8 { r: 1, g: 2, b: 3 }),
        );
        data.instances.push(other);
        data.instances.push(part);

        let body = data.encode(&schema, &NetValueLimits::DEFAULT).unwrap();
        let decoded = JoinData::decode(&schema, &body, &NetValueLimits::DEFAULT).unwrap();
        assert_eq!(decoded, data);
    }

    #[test]
    fn deferred_shared_strings_resolve_after_the_records() {
        let schema = JoinSchema::default()
            .with_classes(vec![SchemaClass::new("Instance").with_properties(vec![
                SchemaProperty::new("Tags", WireType::SHARED_STRING),
            ])])
            .unwrap();
        let payload = b"red\0blue".to_vec();
        let mut data = JoinData::new(1);
        let mut instance = JoinInstance::new(
            Referent {
                peer: 1,
                instance: 9,
            },
            "Instance",
            Referent::NULL,
        );
        instance.properties.insert(
            "Tags".to_owned(),
            Variant::SharedString(rbx_variant::SharedString::new(payload.clone())),
        );
        data.instances.push(instance);
        let body = data.encode(&schema, &NetValueLimits::DEFAULT).unwrap();
        let decoded = JoinData::decode(&schema, &body, &NetValueLimits::DEFAULT).unwrap();
        assert_eq!(
            decoded.instances[0].properties.get("Tags"),
            Some(&Variant::SharedString(rbx_variant::SharedString::new(
                payload
            )))
        );

        // A digest with no resolution record is typed, not guessed.
        let mut stream = Vec::new();
        stream.extend_from_slice(&[0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        stream.extend_from_slice(&[0xAA; 16]);
        stream.extend_from_slice(&[0xFF, 0x00]);
        let mut body = Vec::new();
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&(stream.len() as u32).to_be_bytes());
        body.extend_from_slice(&stream);
        assert!(matches!(
            JoinData::decode(&schema, &body, &NetValueLimits::DEFAULT),
            Err(JoinError::UnresolvedSharedString(_))
        ));
    }

    #[test]
    fn t8_vector_decodes_and_reencodes_the_same_record() {
        let schema = folder_schema();
        let body = [
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x13, 0x00, 0x00, 0x00, 0x0A, 0x28, 0xB5,
            0x2F, 0xFD, 0x20, 0x0A, 0x51, 0x00, 0x00, 0x01, 0x42, 0x00, 0x00, 0x00, 0x03, 0x00,
            0x00, 0xFF, 0x00,
        ];
        let data = JoinData::decode(&schema, &body, &NetValueLimits::DEFAULT).unwrap();
        assert_eq!(data.instances.len(), 1);
        assert_eq!(
            data.instances[0],
            JoinInstance::new(
                Referent {
                    peer: 1,
                    instance: 66,
                },
                "Folder",
                Referent::NULL,
            )
        );
        let encoded = data.encode(&schema, &NetValueLimits::DEFAULT).unwrap();
        let decompressed = rbx_raknet::roblox::decompress_zstd(
            &encoded[12..],
            u32::from_be_bytes([encoded[8], encoded[9], encoded[10], encoded[11]]) as usize,
            NetValueLimits::DEFAULT.max_decompressed_bytes,
        )
        .unwrap();
        assert_eq!(
            decompressed,
            vec![0x01, 0x42, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0xFF, 0x00]
        );
    }
}
