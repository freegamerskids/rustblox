//! The `ID_REPLIC_EVENT` codec.
//!
//! A remote message is one `0x83/0x07` subpacket:
//!
//! ```text
//! referent
//! u16LE global event index
//! <the schema event's arguments, without tags>
//! [deferred shared-string resolution records]
//! ```
//!
//! The instance class is not on the wire. The schema event name selects the
//! operation, following the `[INFERENCE]` mapping of application spec section
//! 10.1 (see [`super::schema`]). A `Tuple` argument carries its own element
//! tags; the section 10.2 rules are implemented by the codec's element
//! encoder: reference `0x1C`, string `0x02` (the no-cache form), number
//! `0x0C`, boolean `0x09`, array `0x1E`, map `0x20`, enum `0x07` with a
//! `u16BE` enum id, the datatype tag from section 9.1, and nil `0x00`.
//!
//! The published tuple/dictionary layout has no key-type byte and no table
//! back-reference (application spec sections 9.5 and 10.2, open question 12),
//! so a non-array table is written as a string-keyed map and numeric keys are
//! stringified. Aliasing is duplicated. Both choices are `[INFERENCE]` forced
//! by the published layout; they are isolated in the private `key_bytes`
//! helper and `RemoteCodec::encode_table`.

use std::collections::HashSet;

use rbx_raknet::wire::{Reader, Writer};
use rbx_variant::{Ref, SharedString, Variant};

use crate::roblox::join::value::{
    DeferredStrings, StringCache, ValueDecoder, ValueEncoder, ValueMode, decode_value,
    encode_value, resolve_value,
};
use crate::roblox::join::wire_type_for_variant;
use crate::roblox::join::{NetValueLimits, NetworkValue, WireType};
use crate::roblox::messages::Referent;

use super::{
    RemoteArgs, RemoteError, RemoteGraph, RemoteInstances, RemoteLimits, RemoteRole, RemoteTableId,
    RemoteValue,
};

/// The `0x83` subpacket id that carries every remote event and function call.
pub const ID_REPLIC_EVENT: u8 = 0x07;

const TAG_NIL: u8 = 0x00;
const TAG_STRING: u8 = 0x01;
const TAG_STRING_NO_CACHE: u8 = 0x02;
const TAG_ENUM: u8 = 0x07;
const TAG_BINARY_STRING: u8 = 0x08;
const TAG_BOOL: u8 = 0x09;
const TAG_DOUBLE: u8 = 0x0C;
const TAG_INSTANCE: u8 = 0x1C;
const TAG_TUPLE: u8 = 0x1D;
const TAG_ARRAY: u8 = 0x1E;
const TAG_DICTIONARY: u8 = 0x1F;
const TAG_MAP: u8 = 0x20;

const WIRE_TUPLE: WireType = WireType::TUPLE;
const WIRE_INT: WireType = WireType::INT;
const WIRE_INSTANCE: WireType = WireType::INSTANCE;
const WIRE_STRING: WireType = WireType::STRING;

/// Which RakNet lane a remote message uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteLane {
    /// Reliable, ordered delivery.
    Reliable,
    /// No delivery or ordering promise.
    Unreliable,
}

/// One remote operation at the typed protocol level.
///
/// The variant selects the hidden event name together with the direction:
/// `Event` uses `OnRemoteServerEvent` on a client sender and `OnClientEvent`
/// on a server sender, and the invocation variants are valid only in their
/// documented direction.
#[derive(Debug, Clone, PartialEq)]
pub enum RemotePayload {
    /// A remote event argument tuple.
    Event(RemoteArgs),
    /// A `RemoteFunction:InvokeServer` call.
    InvokeServer {
        /// The caller's call id.
        call_id: i32,
        /// The caller's `Player` referent when the client writes one.
        player: Option<Ref>,
        /// The argument tuple.
        args: RemoteArgs,
    },
    /// A `RemoteFunction:InvokeClient` call.
    InvokeClient {
        /// The caller's call id.
        call_id: i32,
        /// The argument tuple.
        args: RemoteArgs,
    },
    /// A successful callback return.
    InvokeSuccess {
        /// The invocation's call id.
        call_id: i32,
        /// The callback's return tuple.
        values: RemoteArgs,
    },
    /// An errored callback.
    InvokeError {
        /// The invocation's call id.
        call_id: i32,
        /// The callback's error text.
        message: String,
    },
}

/// One decoded `0x07` body.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedRemote {
    /// The remote instance's referent, in the sender's namespace.
    pub remote: Referent,
    /// The operation and its typed arguments.
    pub payload: RemotePayload,
}

/// The per-direction string cache and deferred-string table.
///
/// The connection keeps one codec for each direction: strings the peer sent
/// and strings this side sends have separate 127-slot caches (application
/// spec section 9.2).
#[derive(Debug, Clone, Default)]
pub struct RemoteCodec {
    strings: StringCache,
    deferred: DeferredStrings,
}

impl RemoteCodec {
    /// An empty codec, as at the start of a session.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets the string cache and every resolved shared string.
    pub fn clear(&mut self) {
        self.strings.clear();
        self.deferred = DeferredStrings::new();
    }

    /// Encodes one `0x07` body.
    ///
    /// # Errors
    ///
    /// Returns [`RemoteError::WrongContext`] for an operation on the wrong
    /// side, [`RemoteError::MissingEvent`] or
    /// [`RemoteError::SchemaMismatch`] when the schema lacks the documented
    /// declaration, [`RemoteError::CyclicTable`] for a cyclic graph, and
    /// [`RemoteError::PayloadTooLarge`] when the encoded body exceeds the
    /// lane's ceiling.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        schema: &crate::roblox::join::JoinSchema,
        role: RemoteRole,
        lane: RemoteLane,
        remote: Referent,
        payload: &RemotePayload,
        instances: &dyn RemoteInstances,
        limits: &RemoteLimits,
    ) -> Result<Vec<u8>, RemoteError> {
        let value_limits = NetValueLimits::DEFAULT;
        let (event_name, class) = event_for(role, payload)?;
        let index = schema
            .global_event_index(event_name)
            .ok_or(RemoteError::MissingEvent {
                class,
                event: event_name,
            })?;
        let declaration =
            schema
                .global_events()
                .get(usize::from(index))
                .ok_or(RemoteError::MissingEvent {
                    class,
                    event: event_name,
                })?;
        let expected = expected_arguments(event_name);
        if declaration.arguments().len() != expected.len()
            || declaration
                .arguments()
                .iter()
                .zip(expected)
                .any(|(argument, ty)| argument.wire_type != *ty)
        {
            return Err(RemoteError::SchemaMismatch {
                event: event_name.to_owned(),
            });
        }

        let mut writer = Writer::with_capacity(64);
        remote.encode(&mut writer);
        writer.u16_le(index);
        match payload {
            RemotePayload::Event(args) => {
                self.encode_tuple(
                    schema,
                    &value_limits,
                    &args.graph,
                    &args.values,
                    &mut writer,
                    instances,
                    limits,
                )?;
            }
            RemotePayload::InvokeServer {
                call_id,
                player,
                args,
            } => {
                writer.var_int(i64::from(*call_id));
                write_referent(player, &mut writer, instances);
                self.encode_tuple(
                    schema,
                    &value_limits,
                    &args.graph,
                    &args.values,
                    &mut writer,
                    instances,
                    limits,
                )?;
            }
            RemotePayload::InvokeClient { call_id, args }
            | RemotePayload::InvokeSuccess {
                call_id,
                values: args,
            } => {
                writer.var_int(i64::from(*call_id));
                self.encode_tuple(
                    schema,
                    &value_limits,
                    &args.graph,
                    &args.values,
                    &mut writer,
                    instances,
                    limits,
                )?;
            }
            RemotePayload::InvokeError { call_id, message } => {
                writer.var_int(i64::from(*call_id));
                self.encode_cached_string(schema, &value_limits, message, &mut writer)?;
            }
        }
        self.flush_deferred(&mut writer);
        let body = writer.into_inner();
        let (lane_limit, reliable) = match lane {
            RemoteLane::Reliable => (limits.reliable_payload_bytes, true),
            RemoteLane::Unreliable => (limits.unreliable_payload_bytes, false),
        };
        if body.len() > lane_limit {
            return Err(RemoteError::PayloadTooLarge {
                reliable,
                size: body.len(),
                limit: lane_limit,
            });
        }
        Ok(body)
    }

    /// Decodes one `0x07` body received in `role`'s context.
    ///
    /// # Errors
    ///
    /// Returns a typed decode error for a malformed body, a
    /// [`RemoteError::WrongDirection`] when the event belongs to the other
    /// side, and [`RemoteError::MissingEvent`] when the schema does not
    /// declare the event index the peer used.
    pub fn decode(
        &mut self,
        schema: &crate::roblox::join::JoinSchema,
        role: RemoteRole,
        body: &[u8],
        instances: &dyn RemoteInstances,
        limits: &RemoteLimits,
    ) -> Result<DecodedRemote, RemoteError> {
        let value_limits = NetValueLimits::DEFAULT;
        let mut reader = Reader::new(body);
        let remote = Referent::decode(&mut reader)?;
        let index = reader.u16_le()?;
        let declaration = schema
            .global_events()
            .get(usize::from(index))
            .ok_or(RemoteError::UnknownEvent(index))?;
        let name = declaration.name();
        if let Some(expected) = receiving_role(name)
            && expected != role
        {
            return Err(RemoteError::WrongDirection {
                event: name.to_owned(),
            });
        }
        let expected = expected_arguments(name);
        if declaration.arguments().len() != expected.len()
            || declaration
                .arguments()
                .iter()
                .zip(expected)
                .any(|(argument, ty)| argument.wire_type != *ty)
        {
            return Err(RemoteError::SchemaMismatch {
                event: name.to_owned(),
            });
        }

        let payload = match name {
            super::EVENT_ON_REMOTE_SERVER | super::EVENT_ON_CLIENT => {
                let args =
                    self.decode_tuple(schema, &value_limits, &mut reader, instances, limits)?;
                RemotePayload::Event(args)
            }
            super::EVENT_ON_INVOKE_SERVER => {
                let call_id = read_call_id(&mut reader)?;
                let player = resolve_referent(Referent::decode(&mut reader)?, instances);
                let args =
                    self.decode_tuple(schema, &value_limits, &mut reader, instances, limits)?;
                RemotePayload::InvokeServer {
                    call_id,
                    player,
                    args,
                }
            }
            super::EVENT_ON_INVOKE_CLIENT => {
                let call_id = read_call_id(&mut reader)?;
                let args =
                    self.decode_tuple(schema, &value_limits, &mut reader, instances, limits)?;
                RemotePayload::InvokeClient { call_id, args }
            }
            super::EVENT_ON_INVOKE_SUCCESS => {
                let call_id = read_call_id(&mut reader)?;
                let values =
                    self.decode_tuple(schema, &value_limits, &mut reader, instances, limits)?;
                RemotePayload::InvokeSuccess { call_id, values }
            }
            super::EVENT_ON_INVOKE_ERROR => {
                let call_id = read_call_id(&mut reader)?;
                let message = self.decode_cached_string(schema, &value_limits, &mut reader)?;
                RemotePayload::InvokeError { call_id, message }
            }
            other => return Err(RemoteError::UnknownEventName(other.to_owned())),
        };
        self.read_resolutions(&value_limits, &mut reader)?;
        Ok(DecodedRemote { remote, payload })
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_tuple(
        &mut self,
        schema: &crate::roblox::join::JoinSchema,
        value_limits: &NetValueLimits,
        graph: &RemoteGraph,
        values: &[RemoteValue],
        writer: &mut Writer,
        instances: &dyn RemoteInstances,
        limits: &RemoteLimits,
    ) -> Result<(), RemoteError> {
        if values.len() > limits.max_table_entries {
            return Err(RemoteError::TableTooLarge {
                limit: limits.max_table_entries,
            });
        }
        writer.var_uint(values.len() as u64);
        let mut visiting = HashSet::new();
        for value in values {
            self.encode_element(
                schema,
                value_limits,
                graph,
                value,
                writer,
                instances,
                limits,
                0,
                &mut visiting,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_element(
        &mut self,
        schema: &crate::roblox::join::JoinSchema,
        value_limits: &NetValueLimits,
        graph: &RemoteGraph,
        value: &RemoteValue,
        writer: &mut Writer,
        instances: &dyn RemoteInstances,
        limits: &RemoteLimits,
        depth: u32,
        visiting: &mut HashSet<u32>,
    ) -> Result<(), RemoteError> {
        match value {
            RemoteValue::Nil => {
                writer.u8(TAG_NIL);
            }
            RemoteValue::Bool(value) => {
                writer.u8(TAG_BOOL).u8(u8::from(*value));
            }
            RemoteValue::Number(value) => {
                writer.u8(TAG_DOUBLE).u64_be(value.to_bits());
            }
            RemoteValue::String(bytes) => {
                writer.u8(TAG_STRING_NO_CACHE).var_string(bytes);
            }
            RemoteValue::Buffer(bytes) => {
                writer.u8(TAG_BINARY_STRING).var_string(bytes);
            }
            RemoteValue::Enum { enumeration, value } => {
                let id = schema
                    .enum_id(enumeration)
                    .ok_or_else(|| RemoteError::UnknownEnum(enumeration.clone()))?;
                writer.u8(TAG_ENUM).u16_be(id).var_uint(u64::from(*value));
            }
            RemoteValue::Instance(reference) => match instances.referent_for(*reference) {
                Some(referent) => {
                    writer.u8(TAG_INSTANCE);
                    referent.encode(writer);
                }
                None => {
                    writer.u8(TAG_NIL);
                }
            },
            RemoteValue::Datatype(variant) => {
                self.encode_datatype(schema, value_limits, variant, writer)?;
            }
            RemoteValue::Table(id) => {
                self.encode_table(
                    schema,
                    value_limits,
                    graph,
                    *id,
                    writer,
                    instances,
                    limits,
                    depth,
                    visiting,
                )?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_table(
        &mut self,
        schema: &crate::roblox::join::JoinSchema,
        value_limits: &NetValueLimits,
        graph: &RemoteGraph,
        id: RemoteTableId,
        writer: &mut Writer,
        instances: &dyn RemoteInstances,
        limits: &RemoteLimits,
        depth: u32,
        visiting: &mut HashSet<u32>,
    ) -> Result<(), RemoteError> {
        let table = graph.get_table(id).ok_or(RemoteError::UnknownTable(id))?;
        if depth >= limits.max_table_depth {
            return Err(RemoteError::TableDepth {
                limit: limits.max_table_depth,
            });
        }
        if table.len() > limits.max_table_entries {
            return Err(RemoteError::TableTooLarge {
                limit: limits.max_table_entries,
            });
        }
        if !visiting.insert(id.get()) {
            return Err(RemoteError::CyclicTable);
        }
        let array = array_len(table);
        match array {
            Some(len) => {
                writer.u8(TAG_ARRAY).var_uint(len as u64);
                for (_, value) in table.entries() {
                    self.encode_element(
                        schema,
                        value_limits,
                        graph,
                        value,
                        writer,
                        instances,
                        limits,
                        depth + 1,
                        visiting,
                    )?;
                }
            }
            None => {
                writer.u8(TAG_MAP).var_uint(table.len() as u64);
                for (key, value) in table.entries() {
                    writer.var_string(&key_bytes(key));
                    self.encode_element(
                        schema,
                        value_limits,
                        graph,
                        value,
                        writer,
                        instances,
                        limits,
                        depth + 1,
                        visiting,
                    )?;
                }
            }
        }
        visiting.remove(&id.get());
        Ok(())
    }

    fn encode_datatype(
        &mut self,
        schema: &crate::roblox::join::JoinSchema,
        value_limits: &NetValueLimits,
        variant: &Variant,
        writer: &mut Writer,
    ) -> Result<(), RemoteError> {
        match variant {
            Variant::String(text) => {
                writer.u8(TAG_STRING_NO_CACHE).var_string(text.as_bytes());
                return Ok(());
            }
            Variant::BinaryString(bytes) => {
                writer.u8(TAG_BINARY_STRING).var_string(bytes);
                return Ok(());
            }
            Variant::Ref(None) => {
                writer.u8(TAG_NIL);
                return Ok(());
            }
            Variant::Ref(Some(_)) | Variant::Enum(_) => {
                // Instance references are written by `encode_element`; an
                // enum datatype has no integer id to write.
                writer.u8(TAG_NIL);
                return Ok(());
            }
            _ => {}
        }
        let Some(ty) = wire_type_for_variant(variant.ty()) else {
            writer.u8(TAG_NIL);
            return Ok(());
        };
        if ty == WireType::ENUM || ty == WireType::INSTANCE || ty == WireType::TUPLE {
            writer.u8(TAG_NIL);
            return Ok(());
        }
        let network = NetworkValue::from_variant(variant, None)?;
        writer.u8(ty.tag());
        let mut encoder = ValueEncoder {
            schema,
            limits: value_limits,
            mode: ValueMode::Incremental,
            deferred: &mut self.deferred,
            strings: Some(&mut self.strings),
            depth: 0,
        };
        encode_value(&network, ty, writer, &mut encoder)?;
        Ok(())
    }

    fn encode_cached_string(
        &mut self,
        schema: &crate::roblox::join::JoinSchema,
        value_limits: &NetValueLimits,
        text: &str,
        writer: &mut Writer,
    ) -> Result<(), RemoteError> {
        let value = NetworkValue::String(text.to_owned());
        let mut encoder = ValueEncoder {
            schema,
            limits: value_limits,
            mode: ValueMode::Incremental,
            deferred: &mut self.deferred,
            strings: Some(&mut self.strings),
            depth: 0,
        };
        encode_value(&value, WIRE_STRING, writer, &mut encoder)?;
        Ok(())
    }

    fn flush_deferred(&mut self, writer: &mut Writer) {
        for (digest, bytes) in self.deferred.pending() {
            writer.bytes(digest).u8(0).var_string(bytes);
        }
        self.deferred.mark_flushed();
    }

    fn decode_cached_string(
        &mut self,
        schema: &crate::roblox::join::JoinSchema,
        value_limits: &NetValueLimits,
        reader: &mut Reader<'_>,
    ) -> Result<String, RemoteError> {
        let mut decoder = ValueDecoder {
            schema,
            limits: value_limits,
            mode: ValueMode::Incremental,
            deferred: &mut self.deferred,
            strings: Some(&mut self.strings),
            depth: 0,
        };
        match decode_value(WIRE_STRING, reader, &mut decoder)? {
            NetworkValue::String(text) => Ok(text),
            _ => Err(RemoteError::Decode(
                crate::roblox::error::DecodeError::InvalidField(
                    "remote error text is not a string",
                ),
            )),
        }
    }

    fn decode_tuple(
        &mut self,
        schema: &crate::roblox::join::JoinSchema,
        value_limits: &NetValueLimits,
        reader: &mut Reader<'_>,
        instances: &dyn RemoteInstances,
        limits: &RemoteLimits,
    ) -> Result<RemoteArgs, RemoteError> {
        let count = reader.var_uint_usize(limits.max_table_entries)?;
        let mut raw = RawGraph::default();
        let mut values = Vec::with_capacity(count);
        for _ in 0..count {
            values.push(self.decode_element(schema, value_limits, reader, &mut raw, limits, 0)?);
        }
        let mut args = RemoteArgs::default();
        for value in values {
            let value = convert_raw(
                value,
                &raw,
                &mut args.graph,
                schema,
                instances,
                limits,
                &self.deferred,
                0,
            )?;
            args.values.push(value);
        }
        Ok(args)
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_element(
        &mut self,
        schema: &crate::roblox::join::JoinSchema,
        value_limits: &NetValueLimits,
        reader: &mut Reader<'_>,
        raw: &mut RawGraph,
        limits: &RemoteLimits,
        depth: u32,
    ) -> Result<RawValue, RemoteError> {
        let tag = reader.u8()?;
        Ok(match tag {
            TAG_NIL => RawValue::Nil,
            TAG_STRING => {
                let text = self.strings.decode(reader, value_limits.max_string_bytes)?;
                RawValue::String(text.into_bytes())
            }
            TAG_STRING_NO_CACHE => {
                RawValue::String(reader.var_string(value_limits.max_string_bytes)?.to_vec())
            }
            TAG_ENUM => RawValue::Enum {
                enum_id: reader.u16_be()?,
                value: u32::try_from(reader.var_uint()?)
                    .map_err(|_| crate::roblox::error::DecodeError::InvalidField("enum value"))?,
            },
            TAG_BINARY_STRING => {
                RawValue::Buffer(reader.var_string(value_limits.max_string_bytes)?.to_vec())
            }
            TAG_BOOL => RawValue::Bool(reader.u8()? != 0),
            TAG_DOUBLE => RawValue::Number(f64::from_bits(reader.u64_be()?)),
            TAG_INSTANCE => RawValue::Reference(Referent::decode(reader)?),
            TAG_TUPLE | TAG_ARRAY => {
                if depth >= limits.max_table_depth {
                    return Err(RemoteError::TableDepth {
                        limit: limits.max_table_depth,
                    });
                }
                let count = reader.var_uint_usize(limits.max_table_entries)?;
                let id = raw.new_table();
                for index in 0..count {
                    let value =
                        self.decode_element(schema, value_limits, reader, raw, limits, depth + 1)?;
                    if !matches!(value, RawValue::Nil) {
                        raw.insert(id, RawKey::Index(index as u32 + 1), value);
                    }
                }
                RawValue::Table(id)
            }
            TAG_DICTIONARY | TAG_MAP => {
                if depth >= limits.max_table_depth {
                    return Err(RemoteError::TableDepth {
                        limit: limits.max_table_depth,
                    });
                }
                let count = reader.var_uint_usize(limits.max_table_entries)?;
                let id = raw.new_table();
                for _ in 0..count {
                    let key =
                        RawKey::String(reader.var_string(value_limits.max_string_bytes)?.to_vec());
                    let value =
                        self.decode_element(schema, value_limits, reader, raw, limits, depth + 1)?;
                    if !matches!(value, RawValue::Nil) {
                        raw.insert(id, key, value);
                    }
                }
                RawValue::Table(id)
            }
            other => {
                let ty = WireType::new(other);
                if !ty.is_known() {
                    return Err(RemoteError::Decode(
                        crate::roblox::error::DecodeError::InvalidField(
                            "remote value tag is not assigned",
                        ),
                    ));
                }
                let mut decoder = ValueDecoder {
                    schema,
                    limits: value_limits,
                    mode: ValueMode::Incremental,
                    deferred: &mut self.deferred,
                    strings: Some(&mut self.strings),
                    depth: 0,
                };
                RawValue::Datatype(decode_value(ty, reader, &mut decoder)?)
            }
        })
    }

    fn read_resolutions(
        &mut self,
        value_limits: &NetValueLimits,
        reader: &mut Reader<'_>,
    ) -> Result<(), RemoteError> {
        while !reader.is_empty() {
            // A chain trailer carries the terminating `0x00` after the
            // subpacket body. A lone zero cannot start a resolution record.
            if reader.remaining() == 1 && reader.rest() == [0] {
                reader.skip(1)?;
                break;
            }
            let digest: [u8; 16] = reader
                .bytes(16)?
                .try_into()
                .map_err(|_| crate::roblox::error::DecodeError::InvalidField("digest length"))?;
            let format = reader.u8()?;
            match format {
                0 => {
                    let bytes = reader.var_string(value_limits.max_string_bytes)?.to_vec();
                    self.deferred.resolve(digest, bytes)?;
                }
                1 => {
                    if self.deferred.get(&digest).is_none() {
                        return Err(RemoteError::Decode(
                            crate::roblox::error::DecodeError::InvalidField(
                                "deferred string was never resolved",
                            ),
                        ));
                    }
                }
                _ => {
                    return Err(RemoteError::Decode(
                        crate::roblox::error::DecodeError::InvalidField("deferred string format"),
                    ));
                }
            }
        }
        Ok(())
    }
}

fn read_call_id(reader: &mut Reader<'_>) -> Result<i32, RemoteError> {
    i32::try_from(reader.var_int()?).map_err(|_| {
        RemoteError::Decode(crate::roblox::error::DecodeError::InvalidField(
            "remote call id",
        ))
    })
}

fn resolve_referent(referent: Referent, instances: &dyn RemoteInstances) -> Option<Ref> {
    if referent.is_null() {
        None
    } else {
        instances.resolve(referent)
    }
}

fn write_referent(player: &Option<Ref>, writer: &mut Writer, instances: &dyn RemoteInstances) {
    match player.and_then(|reference| instances.referent_for(reference)) {
        Some(referent) => referent.encode(writer),
        None => Referent::NULL.encode(writer),
    }
}

fn receiving_role(event: &str) -> Option<RemoteRole> {
    match event {
        super::EVENT_ON_REMOTE_SERVER | super::EVENT_ON_INVOKE_SERVER => Some(RemoteRole::Server),
        super::EVENT_ON_CLIENT | super::EVENT_ON_INVOKE_CLIENT => Some(RemoteRole::Client),
        _ => None,
    }
}

fn event_for(
    role: RemoteRole,
    payload: &RemotePayload,
) -> Result<(&'static str, &'static str), RemoteError> {
    Ok(match (role, payload) {
        (RemoteRole::Client, RemotePayload::Event(_)) => {
            (super::EVENT_ON_REMOTE_SERVER, "RemoteEvent")
        }
        (RemoteRole::Server, RemotePayload::Event(_)) => (super::EVENT_ON_CLIENT, "RemoteEvent"),
        (RemoteRole::Client, RemotePayload::InvokeServer { .. }) => {
            (super::EVENT_ON_INVOKE_SERVER, "RemoteFunction")
        }
        (RemoteRole::Server, RemotePayload::InvokeClient { .. }) => {
            (super::EVENT_ON_INVOKE_CLIENT, "RemoteFunction")
        }
        (_, RemotePayload::InvokeSuccess { .. }) => {
            (super::EVENT_ON_INVOKE_SUCCESS, "RemoteFunction")
        }
        (_, RemotePayload::InvokeError { .. }) => (super::EVENT_ON_INVOKE_ERROR, "RemoteFunction"),
        (RemoteRole::Server, RemotePayload::InvokeServer { .. }) => {
            return Err(RemoteError::WrongContext("InvokeServer"));
        }
        (RemoteRole::Client, RemotePayload::InvokeClient { .. }) => {
            return Err(RemoteError::WrongContext("InvokeClient"));
        }
    })
}

fn expected_arguments(event: &str) -> &'static [WireType] {
    match event {
        super::EVENT_ON_REMOTE_SERVER | super::EVENT_ON_CLIENT => &[WIRE_TUPLE],
        super::EVENT_ON_INVOKE_SERVER => &[WIRE_INT, WIRE_INSTANCE, WIRE_TUPLE],
        super::EVENT_ON_INVOKE_CLIENT | super::EVENT_ON_INVOKE_SUCCESS => &[WIRE_INT, WIRE_TUPLE],
        super::EVENT_ON_INVOKE_ERROR => &[WIRE_INT, WIRE_STRING],
        _ => &[],
    }
}

fn array_len(table: &crate::roblox::remote::RemoteTable) -> Option<usize> {
    let mut index = 0u32;
    for (key, _) in table.entries() {
        index = index.checked_add(1)?;
        match key {
            RemoteValue::Number(number) if number.is_finite() && *number == f64::from(index) => {}
            _ => return None,
        }
    }
    Some(table.len())
}

/// The canonical string form of a table key.
///
/// The published dictionary layout only stores string keys, while the script
/// rules preserve numeric keys as numbers. Rustblox writes numeric keys in
/// their decimal form and every other non-string key through its type name;
/// the exact text is `[INFERENCE]` because application spec section 3.10.3
/// says scripts must not rely on it.
fn key_bytes(key: &RemoteValue) -> Vec<u8> {
    match key {
        RemoteValue::String(bytes) => bytes.clone(),
        RemoteValue::Number(number) => {
            if number.fract() == 0.0 && number.is_finite() {
                format!("{number:.0}").into_bytes()
            } else {
                number.to_string().into_bytes()
            }
        }
        RemoteValue::Bool(value) => {
            if *value {
                b"true".to_vec()
            } else {
                b"false".to_vec()
            }
        }
        RemoteValue::Enum { value, .. } => value.to_string().into_bytes(),
        RemoteValue::Instance(_) => b"Instance".to_vec(),
        RemoteValue::Datatype(variant) => format!("{:?}", variant.ty()).into_bytes(),
        RemoteValue::Buffer(_) => b"buffer".to_vec(),
        RemoteValue::Table(_) => b"table".to_vec(),
        RemoteValue::Nil => b"nil".to_vec(),
    }
}

/// Pairs of tables decoded from one tuple, before shared strings resolve.
#[derive(Debug, Default)]
struct RawGraph {
    tables: Vec<Vec<(RawKey, RawValue)>>,
}

impl RawGraph {
    fn new_table(&mut self) -> u32 {
        let id = self.tables.len() as u32;
        self.tables.push(Vec::new());
        id
    }

    fn insert(&mut self, table: u32, key: RawKey, value: RawValue) {
        if let Some(entries) = self.tables.get_mut(table as usize) {
            if let Some(slot) = entries.iter_mut().find(|(existing, _)| *existing == key) {
                slot.1 = value;
            } else {
                entries.push((key, value));
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum RawKey {
    Index(u32),
    String(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
enum RawValue {
    Nil,
    Bool(bool),
    Number(f64),
    String(Vec<u8>),
    Buffer(Vec<u8>),
    Enum { enum_id: u16, value: u32 },
    Reference(Referent),
    Table(u32),
    Datatype(NetworkValue),
}

#[allow(clippy::too_many_arguments)]
fn convert_raw(
    value: RawValue,
    raw: &RawGraph,
    graph: &mut RemoteGraph,
    schema: &crate::roblox::join::JoinSchema,
    instances: &dyn RemoteInstances,
    limits: &RemoteLimits,
    deferred: &DeferredStrings,
    depth: u32,
) -> Result<RemoteValue, RemoteError> {
    Ok(match value {
        RawValue::Nil => RemoteValue::Nil,
        RawValue::Bool(value) => RemoteValue::Bool(value),
        RawValue::Number(value) => RemoteValue::Number(value),
        RawValue::String(bytes) => RemoteValue::String(bytes),
        RawValue::Buffer(bytes) => RemoteValue::Buffer(bytes),
        RawValue::Enum { enum_id, value } => RemoteValue::Enum {
            enumeration: schema
                .enum_by_id(enum_id)
                .ok_or(RemoteError::UnknownEnumId(enum_id))?
                .name()
                .to_owned(),
            value,
        },
        RawValue::Reference(referent) => match resolve_referent(referent, instances) {
            Some(reference) => RemoteValue::Instance(reference),
            None => RemoteValue::Nil,
        },
        RawValue::Table(id) => {
            if depth >= limits.max_table_depth {
                return Err(RemoteError::TableDepth {
                    limit: limits.max_table_depth,
                });
            }
            let entries = raw
                .tables
                .get(id as usize)
                .ok_or(RemoteError::UnknownTable(RemoteTableId::new(id)))?;
            let table = graph.new_table();
            for (key, value) in entries {
                let key = match key {
                    RawKey::Index(index) => RemoteValue::Number(f64::from(*index)),
                    RawKey::String(bytes) => RemoteValue::String(bytes.clone()),
                };
                let value = convert_raw(
                    value.clone(),
                    raw,
                    graph,
                    schema,
                    instances,
                    limits,
                    deferred,
                    depth + 1,
                )?;
                graph.insert(table, key, value)?;
            }
            RemoteValue::Table(table)
        }
        RawValue::Datatype(value) => {
            let value = resolve_value(value, deferred)?;
            network_to_remote(value, schema, instances)?
        }
    })
}

fn network_to_remote(
    value: NetworkValue,
    schema: &crate::roblox::join::JoinSchema,
    instances: &dyn RemoteInstances,
) -> Result<RemoteValue, RemoteError> {
    Ok(match value {
        NetworkValue::Nil => RemoteValue::Nil,
        NetworkValue::Bool(value) => RemoteValue::Bool(value),
        NetworkValue::Int32(value) => RemoteValue::Number(f64::from(value)),
        NetworkValue::Int64(value) => RemoteValue::Number(value as f64),
        NetworkValue::Float32(value) => RemoteValue::Number(f64::from(value)),
        NetworkValue::Float64(value) => RemoteValue::Number(value),
        NetworkValue::String(value) => RemoteValue::String(value.into_bytes()),
        NetworkValue::ProtectedString(value) => RemoteValue::String(value.into_bytes()),
        NetworkValue::BinaryString(value) => RemoteValue::Buffer(value),
        NetworkValue::Enum {
            enum_id: Some(id),
            value,
        } => RemoteValue::Enum {
            enumeration: schema
                .enum_by_id(id)
                .ok_or(RemoteError::UnknownEnumId(id))?
                .name()
                .to_owned(),
            value,
        },
        NetworkValue::Enum { enum_id: None, .. } => RemoteValue::Nil,
        NetworkValue::Reference(referent) => match resolve_referent(referent, instances) {
            Some(reference) => RemoteValue::Instance(reference),
            None => RemoteValue::Nil,
        },
        NetworkValue::SharedString(value) => {
            RemoteValue::Datatype(Variant::SharedString(SharedString::new(value.as_bytes())))
        }
        NetworkValue::SharedStringDigest(_) => {
            return Err(RemoteError::UnresolvedSharedString);
        }
        other => match other.to_variant() {
            Ok(value) => RemoteValue::Datatype(value),
            // A wire-only value has no script representation. A conforming
            // sender turned it into `nil` already; a foreign one is dropped
            // value-by-value rather than failing the whole message.
            Err(_) => RemoteValue::Nil,
        },
    })
}
