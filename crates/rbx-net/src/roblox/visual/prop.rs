//! The `0x03` property-update body shared by the specialised channels.
//!
//! Section 8.1's layout is one referent, a little-endian `u16` global
//! property index, a `hasVersion` byte and the declared property's value.
//! Server-to-client updates write `hasVersion = 0`; the versioned
//! client-to-server form belongs to the physics upload and is not produced
//! here.

use rbx_raknet::wire::{Reader, Writer};

use crate::roblox::join::value::{
    DeferredStrings, StringCache, ValueDecoder, ValueEncoder, ValueMode, decode_value, encode_value,
};
use crate::roblox::join::{JoinError, JoinSchema, NetValueLimits, NetworkValue, WireType};
use crate::roblox::messages::Referent;

use super::channel::ID_REPLIC_PROP;

/// One decoded property update.
pub(crate) struct DecodedProperty {
    /// The updated instance.
    pub(crate) referent: Referent,
    /// The global property index from the body.
    pub(crate) index: u16,
    /// The decoded value.
    pub(crate) value: NetworkValue,
}

/// Encodes one server-to-client `0x03` body.
///
/// `index` must be the schema's global index for `value`'s declared property.
pub(crate) fn encode_body(
    referent: Referent,
    index: u16,
    wire_type: WireType,
    value: &NetworkValue,
    schema: &JoinSchema,
    limits: &NetValueLimits,
) -> Result<Vec<u8>, JoinError> {
    let mut deferred = DeferredStrings::new();
    let mut cache = StringCache::new();
    let mut context = ValueEncoder {
        schema,
        limits,
        mode: ValueMode::Incremental,
        deferred: &mut deferred,
        strings: Some(&mut cache),
        depth: 0,
    };
    let mut writer = Writer::new();
    referent.encode(&mut writer);
    writer.u16_le(index);
    writer.u8(0);
    encode_value(value, wire_type, &mut writer, &mut context)?;
    Ok(writer.into_inner())
}

/// Decodes one server-to-client `0x03` body.
pub(crate) fn decode_body(
    schema: &JoinSchema,
    body: &[u8],
    limits: &NetValueLimits,
) -> Result<DecodedProperty, JoinError> {
    let mut reader = Reader::new(body);
    let decoded = decode_one(schema, &mut reader, limits)?;
    if !reader.is_empty() {
        return Err(JoinError::TrailingBytes {
            remaining: reader.remaining(),
        });
    }
    Ok(decoded)
}

/// Decodes a run of `0x03` bodies from one `ChainRemainder`.
///
/// The session's chain walk cannot delimit a `0x03` body without the schema,
/// so a chain with several property updates arrives as one remainder. Each
/// body is self-delimiting once its global index selects the declared value
/// type, so this function walks the run to its end.
pub(crate) fn decode_bodies(
    schema: &JoinSchema,
    bytes: &[u8],
    limits: &NetValueLimits,
) -> Result<Vec<DecodedProperty>, JoinError> {
    let mut reader = Reader::new(bytes);
    let mut decoded = Vec::new();
    loop {
        decoded.push(decode_one(schema, &mut reader, limits)?);
        if reader.is_empty() {
            break;
        }
        match reader.u8().map_err(JoinError::from)? {
            ID_REPLIC_PROP => {}
            0 => {
                if !reader.is_empty() {
                    return Err(JoinError::InvalidField("bytes after the chain terminator"));
                }
                break;
            }
            _ => return Err(JoinError::InvalidField("non-property chain item")),
        }
    }
    Ok(decoded)
}

fn decode_one(
    schema: &JoinSchema,
    reader: &mut Reader<'_>,
    limits: &NetValueLimits,
) -> Result<DecodedProperty, JoinError> {
    let referent = Referent::decode(reader).map_err(JoinError::from)?;
    if referent.is_null() {
        return Err(JoinError::InvalidField("null property referent"));
    }
    let index = reader.u16_le().map_err(JoinError::from)?;
    let Some(property) = schema.global_properties().get(usize::from(index)) else {
        return Err(JoinError::InvalidField("global property index"));
    };
    let wire_type = property.wire_type();
    let versioned = reader.u8().map_err(JoinError::from)?;
    if versioned != 0 {
        return Err(JoinError::InvalidField(
            "server-to-client property update has a version",
        ));
    }
    let mut deferred = DeferredStrings::new();
    let mut cache = StringCache::new();
    let mut context = ValueDecoder {
        schema,
        limits,
        mode: ValueMode::Incremental,
        deferred: &mut deferred,
        strings: Some(&mut cache),
        depth: 0,
    };
    let value = decode_value(wire_type, reader, &mut context)?;
    Ok(DecodedProperty {
        referent,
        index,
        value,
    })
}
