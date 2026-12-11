//! The join-data application layer.
//!
//! This module owns the `0x0B` `ID_REPLIC_JOIN_DATA` body and the schema that
//! gives its class ids, local property indices and enum ids meaning. It sits
//! above the landed opaque session: [`JoinData`] is encoded to one or more
//! bodies, the server sends them with
//! [`ServerSession::send_join_data`](crate::roblox::ServerSession::send_join_data),
//! and the client can decode the bodies it received with
//! [`ClientSession::decode_join_data`](crate::roblox::ClientSession::decode_join_data).
//!
//! # Wire shape
//!
//! The `0x0B` body is a big-endian instance count, a big-endian compressed
//! length, a big-endian decompressed length, then a zstd frame of creation
//! records (section 5.6). A zero count is the four-byte zero word; a zero
//! compressed length conventionally means the following bytes are stored
//! uncompressed.
//!
//! A creation record is a referent, a little-endian `u16` class id, a
//! `deleteOnDisconnect` byte, one property round for join data (two for
//! incremental records), and a parent referent (section 7). Property sets use
//! local indices and values keyed by the schema's declared wire type. Shared
//! strings carry a digest and their bytes follow the records in first-use
//! order (section 9.2).
//!
//! # Conversions
//!
//! [`JoinData::from_tree`] and [`JoinData::to_tree`] move between the wire
//! value model and `rbx_formats::Tree`. [`JoinData::import_into`] then uses
//! the existing `rbx_formats::dom::tree_to_dom` bridge to materialize a live
//! `rbx_dom` tree. A value with no wire encoding is reported as
//! [`JoinError::UnsupportedValue`], never silently dropped.
//!
//! # Confidence
//!
//! The layout is the one section 9 specifies. The isolated choices are
//! documented on [`value`] and in the implementation notes appended to
//! `docs/spec/net-application-roblox.md`.

mod data;
mod error;
mod schema;
pub mod value;

pub use data::{ID_REPLIC_JOIN_DATA, JoinData, JoinInstance, import_tree};
pub use error::JoinError;
pub use schema::{
    GlobalProperty, JoinSchema, SCHEMA_VERSION, SchemaClass, SchemaEnum, SchemaEvent,
    SchemaEventArg, SchemaProperty,
};
pub use value::{
    DeferredStrings, MAX_WIRE_TAG, NetValueLimits, NetworkValue, PROTECTED_STRING_CARRIES_BYTES,
    StringCache, WireType, decode_axes, decode_faces, decode_tags, encode_axes, encode_faces,
    encode_tags, shared_string_digest, special_rotation, special_selector, variant_type_name,
    wire_type_for_variant,
};

/// The decoder limits for join data and its schema.
///
/// This is the historical name of [`NetValueLimits`] and is kept as an alias
/// so callers can spell the limit set after the layer it bounds.
pub type JoinDataLimits = NetValueLimits;
