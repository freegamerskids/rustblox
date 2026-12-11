//! The `0x83` application chain and its compressed batch.
//!
//! The session layer does not interpret replication grammar. It validates the
//! chain envelope, unwraps the transport-owned `0x83/0x16` compressed batch and
//! hands every payload to a registered [`ApplicationHandler`] as opaque bytes.
//! A chain item whose body length needs the application schema arrives as
//! [`ApplicationMessage::ChainRemainder`]; the handler then owns the rest of the
//! chain, exactly as `docs/spec/net-transport-roblox.md` section 9.2 requires.
//!
//! Decompression of incoming batches goes through `rbx-raknet`'s
//! [`CompressedBatch`] and
//! [`BatchData`]. Outgoing batches are compressed
//! here with the same codecs (`ruzstd` for Zstd, `lz4_flex` for raw LZ4 blocks)
//! because `rbx-raknet` is decode-only.

use rbx_raknet::Reliability;
use rbx_raknet::roblox::{
    BatchData, ChainTrailer, CompressedBatch, decode_chain_body, decode_compressed_packet,
    decode_data_message,
};

use crate::roblox::error::{DecodeError, Error};
use crate::roblox::remote::ID_REPLIC_EVENT;

/// The replication container message id.
pub const ID_DATA: u8 = 0x83;
/// The compressed batch sub-message id.
pub const ID_COMPRESSED_BATCH: u8 = 0x16;
/// The chain terminator sub-message id.
pub const ID_REPLIC_END: u8 = 0x00;
/// The LZ4 compressed application packet id.
pub const ID_COMPRESSED_PACKET: u8 = 0xA9;

/// The compression algorithm of an outgoing `0x16` batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchCompression {
    /// Store the bytes unchanged (`flags = 0x02`).
    Stored,
    /// Compress with Zstd (`flags = 0x00`, the observed current value).
    Zstd,
    /// Compress as a raw LZ4 block (`flags = 0x01`, a candidate).
    Lz4,
}

impl BatchCompression {
    /// The `0x16` flags byte this algorithm writes.
    pub const fn flag(self) -> u8 {
        match self {
            Self::Zstd => 0x00,
            Self::Lz4 => 0x01,
            Self::Stored => 0x02,
        }
    }
}

/// One opaque application payload handed to a handler.
///
/// The bytes are borrowed from the session's receive buffer or from a
/// decompression buffer that lives for the handler call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationMessage<'a> {
    /// A `0x83` chain item whose body length the transport could delimit.
    ChainItem {
        /// The sub-message id.
        id: u8,
        /// The opaque body.
        body: &'a [u8],
    },
    /// An unknown chain id plus the rest of the chain. The application schema
    /// is needed to find the next sub-message, so the rest is opaque.
    ChainRemainder {
        /// The unknown sub-message id.
        id: u8,
        /// Every byte after the id, up to the end of the chain.
        rest: &'a [u8],
    },
    /// The decompressed content of a `0x83/0x16` batch: a chain-item stream
    /// without the `0x83` id and without a `0x00` terminator.
    CompressedBatch {
        /// The decompressed bytes.
        bytes: &'a [u8],
    },
    /// A top-level application message the session does not interpret.
    Message {
        /// The message id.
        id: u8,
        /// The opaque body.
        body: &'a [u8],
    },
    /// The decompressed `0x97` schema and snapshot.
    Schema {
        /// The wire form the frame used.
        format: rbx_raknet::roblox::SchemaFormat,
        /// The decompressed schema.
        bytes: &'a [u8],
    },
}

impl ApplicationMessage<'_> {
    /// The opaque payload bytes without their envelope.
    pub fn payload(&self) -> &[u8] {
        match self {
            Self::ChainItem { body, .. } | Self::Message { body, .. } => body,
            Self::ChainRemainder { rest, .. } => rest,
            Self::CompressedBatch { bytes } => bytes,
            Self::Schema { bytes, .. } => bytes,
        }
    }
}

/// A registered application payload sink.
///
/// The session calls this once per chain item, once per decompressed batch and
/// once per schema. It never calls it for an empty `0x83` keepalive chain.
pub trait ApplicationHandler {
    /// Receives one opaque payload.
    fn on_application(&mut self, message: ApplicationMessage<'_>);
}

impl<F> ApplicationHandler for F
where
    F: for<'a> FnMut(ApplicationMessage<'a>),
{
    fn on_application(&mut self, message: ApplicationMessage<'_>) {
        self(message);
    }
}

/// The callback a session installs to receive `0x07` chain bodies.
pub(crate) type RemoteSink<'a> = &'a mut dyn FnMut(Reliability, &[u8]) -> Result<(), Error>;

/// Mutable state threaded through one application dispatch.
struct DispatchContext<'a> {
    handler: Option<&'a mut (dyn ApplicationHandler + 'static)>,
    remote: Option<RemoteSink<'a>>,
    join_data: Option<&'a mut Vec<Vec<u8>>>,
    reliability: Reliability,
}

/// Validates and dispatches one application message, routing `0x07` chain
/// items to `remote` instead of the opaque handler.
///
/// The remote sink exists only when the session has remote support enabled;
/// without it a `0x07` item stays an ordinary [`ApplicationMessage::ChainItem`]
/// for the handler.
pub(crate) fn dispatch_with_remote<'a>(
    handler: Option<&'a mut (dyn ApplicationHandler + 'static)>,
    remote: Option<RemoteSink<'a>>,
    join_data: Option<&'a mut Vec<Vec<u8>>>,
    reliability: Reliability,
    message: &[u8],
    limits: &rbx_raknet::Limits,
) -> Result<(), Error> {
    let mut context = DispatchContext {
        handler,
        remote,
        join_data,
        reliability,
    };
    dispatch_message(&mut context, message, limits)
}

fn dispatch_message(
    context: &mut DispatchContext<'_>,
    message: &[u8],
    limits: &rbx_raknet::Limits,
) -> Result<(), Error> {
    let Some((&id, body)) = message.split_first() else {
        return Err(Error::Decode(DecodeError::Truncated {
            needed: 1,
            remaining: 0,
        }));
    };
    match id {
        ID_DATA => dispatch_chain(context, message, limits),
        ID_COMPRESSED_PACKET => {
            let packet = decode_compressed_packet(message, limits).map_err(DecodeError::from)?;
            let bytes = match packet.data {
                BatchData::Plain(bytes) => bytes,
                BatchData::Compressed(_) => {
                    return Err(Error::Unsupported("LZ4 packet codec is disabled"));
                }
            };
            if bytes.is_empty() {
                return Err(Error::Decode(DecodeError::InvalidField(
                    "empty compressed packet",
                )));
            }
            dispatch_message(context, bytes.as_ref(), limits)
        }
        _ => {
            if let Some(handler) = context.handler.as_deref_mut() {
                handler.on_application(ApplicationMessage::Message { id, body });
            }
            Ok(())
        }
    }
}

fn dispatch_chain(
    context: &mut DispatchContext<'_>,
    message: &[u8],
    limits: &rbx_raknet::Limits,
) -> Result<(), Error> {
    let chain = decode_data_message(message, limits).map_err(DecodeError::from)?;
    for item in chain.items {
        if item.id == crate::roblox::join::ID_REPLIC_JOIN_DATA
            && let Some(sink) = context.join_data.as_deref_mut()
        {
            sink.push(item.body.to_vec());
        }
        if item.id == ID_COMPRESSED_BATCH {
            let batch = CompressedBatch::decode(item.body, limits).map_err(DecodeError::from)?;
            let data = batch.decompress(limits).map_err(DecodeError::from)?;
            let bytes = match &data {
                BatchData::Plain(bytes) => bytes.as_ref(),
                BatchData::Compressed(_) => {
                    return Err(Error::Unsupported("Zstd/LZ4 batch codec is disabled"));
                }
            };
            if bytes.is_empty() {
                return Err(Error::Decode(DecodeError::InvalidField(
                    "empty compressed batch",
                )));
            }
            if let Some(sink) = context.remote.as_deref_mut() {
                dispatch_remote_batch(sink, context.reliability, bytes, limits)?;
            }
            if let Some(sink) = context.handler.as_deref_mut() {
                sink.on_application(ApplicationMessage::CompressedBatch { bytes });
            }
            continue;
        }
        if item.id == ID_REPLIC_EVENT
            && let Some(sink) = context.remote.as_deref_mut()
        {
            sink(context.reliability, item.body)?;
            continue;
        }
        if let Some(sink) = context.handler.as_deref_mut() {
            sink.on_application(ApplicationMessage::ChainItem {
                id: item.id,
                body: item.body,
            });
        }
    }
    if let ChainTrailer::Unknown { id, rest } = chain.trailer {
        // `0x07` has no self-delimited body, so the transport leaves it and
        // the chain terminator as the trailer. The remote decoder accepts the
        // trailing `0x00` as the chain end.
        if id == ID_REPLIC_EVENT
            && let Some(sink) = context.remote.as_deref_mut()
        {
            sink(context.reliability, rest)?;
            return Ok(());
        }
        if let Some(sink) = context.handler.as_deref_mut() {
            sink.on_application(ApplicationMessage::ChainRemainder { id, rest });
        }
    }
    Ok(())
}

/// Routes a `0x07` item out of a decompressed batch to the remote decoder.
///
/// A batch is a chain-item stream without the `0x83` id and without a
/// terminator, so the `0x07` body is the batch's trailing unknown item, just
/// as it is in a plain chain. A batch whose parse fails is left entirely to
/// the opaque handler.
fn dispatch_remote_batch<F>(
    sink: &mut F,
    reliability: Reliability,
    bytes: &[u8],
    limits: &rbx_raknet::Limits,
) -> Result<(), Error>
where
    F: FnMut(Reliability, &[u8]) -> Result<(), Error> + ?Sized,
{
    let Ok(chain) = decode_chain_body(bytes, limits) else {
        return Ok(());
    };
    if let ChainTrailer::Unknown {
        id: ID_REPLIC_EVENT,
        rest,
    } = chain.trailer
    {
        sink(reliability, rest)?;
    }
    Ok(())
}

/// Encodes one `0x16` item body for `algorithm`.
pub fn encode_batch_item(
    algorithm: BatchCompression,
    bytes: &[u8],
    limits: &rbx_raknet::Limits,
) -> Result<Vec<u8>, Error> {
    if bytes.is_empty() {
        return Err(Error::State("cannot encode an empty compressed batch"));
    }
    if bytes.len() > limits.max_uncompressed_bytes {
        return Err(Error::LimitExceeded {
            field: "compressed batch",
            limit: limits.max_uncompressed_bytes,
        });
    }
    let length = u32::try_from(bytes.len()).map_err(|_| Error::LimitExceeded {
        field: "compressed batch",
        limit: limits.max_uncompressed_bytes,
    })?;
    let payload = match algorithm {
        BatchCompression::Stored => bytes.to_vec(),
        BatchCompression::Zstd => {
            ruzstd::encoding::compress_to_vec(bytes, ruzstd::encoding::CompressionLevel::Fastest)
        }
        BatchCompression::Lz4 => lz4_flex::block::compress(bytes),
    };
    if payload.len() > limits.max_uncompressed_bytes.saturating_add(1024) {
        return Err(Error::LimitExceeded {
            field: "compressed payload",
            limit: limits.max_uncompressed_bytes.saturating_add(1024),
        });
    }
    let compressed_length = match algorithm {
        // The stored form declares equal lengths; a zero length is the legacy
        // "no compression" convention and is accepted on decode too.
        BatchCompression::Stored => length,
        _ => u32::try_from(payload.len()).map_err(|_| Error::LimitExceeded {
            field: "compressed payload",
            limit: limits.max_uncompressed_bytes,
        })?,
    };
    let mut item = Vec::with_capacity(10 + payload.len());
    item.push(algorithm.flag());
    item.extend_from_slice(&compressed_length.to_le_bytes());
    item.extend_from_slice(&length.to_le_bytes());
    item.extend_from_slice(&payload);
    // One opaque trailer byte, excluded from the payload and never fed to the
    // decompressor (spec section 9.5; open question 17).
    item.push(0);
    Ok(item)
}

/// Encodes a complete `0x83` message carrying one compressed batch.
pub fn encode_batch_message(
    algorithm: BatchCompression,
    bytes: &[u8],
    limits: &rbx_raknet::Limits,
) -> Result<Vec<u8>, Error> {
    let item = encode_batch_item(algorithm, bytes, limits)?;
    Ok(rbx_raknet::roblox::encode_data_message(
        &[(ID_COMPRESSED_BATCH, item.as_slice())],
        limits,
    )?)
}

/// Encodes a complete `0x83` chain from opaque sub-messages.
pub fn encode_chain(items: &[(u8, &[u8])], limits: &rbx_raknet::Limits) -> Result<Vec<u8>, Error> {
    Ok(rbx_raknet::roblox::encode_data_message(items, limits)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: rbx_raknet::Limits = rbx_raknet::Limits::DEFAULT;

    #[derive(Default)]
    struct Recorder {
        messages: Vec<(u8, Vec<u8>)>,
    }

    impl ApplicationHandler for Recorder {
        fn on_application(&mut self, message: ApplicationMessage<'_>) {
            let tag = match message {
                ApplicationMessage::ChainItem { id, .. } => id,
                ApplicationMessage::ChainRemainder { id, .. } => id,
                ApplicationMessage::CompressedBatch { .. } => 0x16,
                ApplicationMessage::Message { id, .. } => id,
                ApplicationMessage::Schema { .. } => 0x97,
            };
            self.messages.push((tag, message.payload().to_vec()));
        }
    }

    #[test]
    fn every_algorithm_round_trips_through_the_handler() {
        let payload = b"the quick brown fox jumps over the lazy dog".repeat(8);
        for algorithm in [
            BatchCompression::Stored,
            BatchCompression::Zstd,
            BatchCompression::Lz4,
        ] {
            let message = encode_batch_message(algorithm, &payload, &LIMITS).unwrap();
            let mut recorder = Recorder::default();
            dispatch_with_remote(
                Some(&mut recorder),
                None,
                None,
                Reliability::ReliableOrdered,
                &message,
                &LIMITS,
            )
            .unwrap();
            assert_eq!(recorder.messages.len(), 1);
            assert_eq!(recorder.messages[0].0, 0x16);
            assert_eq!(recorder.messages[0].1, payload);
        }
    }

    #[test]
    fn stored_vector_matches_the_spec_shape() {
        let message = encode_batch_item(BatchCompression::Stored, b"hello", &LIMITS).unwrap();
        assert_eq!(
            message,
            vec![
                0x02, 0x05, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, b'h', b'e', b'l', b'l', b'o',
                0x00
            ]
        );
    }

    #[test]
    fn known_items_and_unknown_remainders() {
        let known = [0x10u8, 0x00, 0x00, 0x00, 0x0D];
        let message = encode_chain(&[(0x10, &known[1..])], &LIMITS).unwrap();
        let mut recorder = Recorder::default();
        dispatch_with_remote(
            Some(&mut recorder),
            None,
            None,
            Reliability::ReliableOrdered,
            &message,
            &LIMITS,
        )
        .unwrap();
        assert_eq!(recorder.messages, vec![(0x10, vec![0, 0, 0, 0x0D])]);

        let unknown = [ID_DATA, 0x02, 0xAA, 0xBB, 0xCC, 0x00];
        let mut recorder = Recorder::default();
        dispatch_with_remote(
            Some(&mut recorder),
            None,
            None,
            Reliability::ReliableOrdered,
            &unknown,
            &LIMITS,
        )
        .unwrap();
        assert_eq!(
            recorder.messages,
            vec![(0x02, vec![0xAA, 0xBB, 0xCC, 0x00])]
        );
    }

    #[test]
    fn empty_chains_are_keepalives() {
        let mut recorder = Recorder::default();
        dispatch_with_remote(
            Some(&mut recorder),
            None,
            None,
            Reliability::ReliableOrdered,
            &[ID_DATA, 0x00],
            &LIMITS,
        )
        .unwrap();
        assert!(recorder.messages.is_empty());
    }

    #[test]
    fn remote_items_inside_a_compressed_batch_reach_the_sink() {
        let inner = [0x07u8, 0x01, 0x2A, 0x00, 0x00, 0x00];
        let item = encode_batch_item(BatchCompression::Stored, &inner, &LIMITS).unwrap();
        let message = encode_chain(&[(0x16, item.as_slice())], &LIMITS).unwrap();
        let mut recorder = Recorder::default();
        let mut bodies = Vec::new();
        let mut sink = |_: Reliability, body: &[u8]| -> Result<(), Error> {
            bodies.push(body.to_vec());
            Ok(())
        };
        dispatch_with_remote(
            Some(&mut recorder),
            Some(&mut sink),
            None,
            Reliability::ReliableOrdered,
            &message,
            &LIMITS,
        )
        .unwrap();
        assert_eq!(bodies, vec![vec![0x01, 0x2A, 0x00, 0x00, 0x00]]);
        assert_eq!(recorder.messages.len(), 1);
        assert_eq!(recorder.messages[0].0, 0x16);
        assert_eq!(recorder.messages[0].1, inner);
    }

    #[test]
    fn malformed_compressed_batches_are_typed_errors() {
        let mut recorder = Recorder::default();
        for message in [
            vec![ID_DATA],
            vec![ID_DATA, ID_COMPRESSED_BATCH],
            vec![ID_DATA, ID_COMPRESSED_BATCH, 0x00],
            vec![ID_DATA, ID_COMPRESSED_BATCH, 0xFF],
            vec![ID_DATA, ID_COMPRESSED_BATCH, 0x00, 0xFF, 0xFF, 0xFF, 0xFF],
            vec![
                ID_DATA,
                ID_COMPRESSED_BATCH,
                0x02,
                0x02,
                0x00,
                0x00,
                0x00,
                0x02,
                0x00,
                0x00,
                0x00,
                0x01,
                0x00,
            ],
            vec![ID_DATA, 0x01],
            vec![ID_DATA, 0x01, 0x01],
        ] {
            assert!(
                dispatch_with_remote(
                    Some(&mut recorder),
                    None,
                    None,
                    Reliability::ReliableOrdered,
                    &message,
                    &LIMITS
                )
                .is_err()
            );
        }
    }
}
