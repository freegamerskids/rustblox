//! The Roblox session layer over `rbx-raknet`.
//!
//! This module is `rbx-net`'s protocol layer. It owns the application
//! handshake above RakNet: the client's
//! `0xA7`/`0x90`/`0x92`/`0x8A`/`0x8F` join, the server's
//! `0x93`/`0x9B`/`0x81`/`0x97`/`0x84` reply, the `0x04` marker echo, the
//! `0x83` application chain (including the `0x16` compressed batch) and the
//! `0x98`/`0x15` rejection path.
//!
//! The layer is deliberately socket-free in shape: sessions talk to a
//! [`Transport`], and every entry point that needs time takes an explicit
//! `now_ms`. Tests drive an in-memory [`MemoryTransport`] pair that wraps
//! `rbx-raknet`'s [`LossyLink`](rbx_raknet::LossyLink); a host can instead use
//! the non-blocking [`UdpTransport`].
//!
//! # Boundaries
//!
//! - [`TicketVerifier`] is the only authentication
//!   authority. The session parses the `0x8A` envelope, hands the opaque
//!   ticket to the verifier, and stores only the returned
//!   [`VerifiedIdentity`]. It never logs or caches
//!   the ticket.
//! - Application payloads are opaque. [`ApplicationHandler`] receives chain
//!   items, decompressed batches, schemas and unknown top-level messages; the
//!   replication grammar belongs to a higher layer.
//!
//! # Confidence
//!
//! The join and post-join layouts follow the transport and application specs.
//! The OPEN choices are isolated in the constants and builders documented on
//! [`messages`]; the implementation notes in
//! `docs/spec/net-transport-roblox.md` section 17 record them.

pub mod application;
pub mod build_security;
pub mod error;
pub mod join;
pub mod join_security;
pub mod join_ticket;
pub mod messages;
pub mod physics;
pub mod remote;
pub mod rtcio;
pub mod rupp;
pub mod session;
pub mod transport;
pub mod visual;

pub use application::{
    ApplicationHandler, ApplicationMessage, BatchCompression, ID_COMPRESSED_BATCH,
    ID_COMPRESSED_PACKET, ID_DATA, ID_REPLIC_END, encode_batch_item, encode_batch_message,
    encode_chain,
};
pub use build_security::{
    ANDROID_CLIENT_INFO_CAPABILITIES, ANDROID_CLIENT_INFO_SYNC_FLAGS, ANDROID_CLIENT_INFO_TRAILER,
    ANDROID_CLIENT_VERSION, ANDROID_SECURITY_KEY, CRYPTO_HASH, ClientBuild, PLACE_NONCE_MIX,
    SECURITY_KEY, SECURITY_KEY_BASE, SECURITY_MIX_1, SECURITY_MIX_2, android_mix32,
    crypto_hash_seed, mix32, place_nonce, ticket_hash, ticket_hash_xor, xxh32,
};
pub use error::{DecodeError, Error, JoinRejection, TransportError};
pub use join::{
    DeferredStrings, JoinData, JoinDataLimits, JoinError, JoinInstance, JoinSchema, NetworkValue,
    StringCache, WireType,
};
pub use join_security::{
    ChallengeSolver, LiveSessionCrypto, Ocr2Fields, SecretBytes, SecureTransport, SecurityError,
    TicketSealer,
};
pub use join_ticket::{JoinTicketError, decrypt_server_fields, public_point_for_scalar};
pub use messages::{
    CLIENT_INFO_FLAGS, Challenge, ChallengeAnswer, ClientInfo, ClientInfoV1, CurrentTicket,
    EarlyData, FeatureEntry, FeatureReply, Globals, ID_TICKET_PROOF, JoinLimits, JoinReply,
    JoinRequest, LegacyTicket, MARKER_LITTLE_ENDIAN, PlaceNonce, Referent, SCHEMA_MAGIC,
    SchemaInfo, ServiceEntry, SpawnName, SubmitTicket, TICKET_HASH_OFFSET, decode_marker,
    decode_marker_ack, decode_schema_frame, encode_marker, encode_marker_ack, encode_schema_frame,
    encode_ticket_proof,
};
pub use physics::{
    AppliedMotion, ChildBody, ClientBody, HistoryFrame, HumanoidState, ID_PHYSICS, ID_TIMESTAMP,
    Motor, NetworkStateTracker, NetworkStateUpdate, PhysicsApplyReport, PhysicsDirection,
    PhysicsError, PhysicsFrame, PhysicsLimits, PhysicsMessage, PhysicsPacket, PhysicsReplica,
    PhysicsSnapshot, PhysicsTimestamp, ServerBody, broadcast_physics,
};
pub use remote::{
    DecodedRemote, DefaultInstanceMap, DiscardReason, EVENT_ON_CLIENT, EVENT_ON_INVOKE_CLIENT,
    EVENT_ON_INVOKE_ERROR, EVENT_ON_INVOKE_SERVER, EVENT_ON_INVOKE_SUCCESS, EVENT_ON_REMOTE_SERVER,
    ID_REPLIC_EVENT, OutgoingRemote, RemoteArgs, RemoteBoundary, RemoteCall, RemoteCodec,
    RemoteDelivery, RemoteError, RemoteGraph, RemoteInstance, RemoteInstances, RemoteKind,
    RemoteLane, RemoteLimits, RemotePayload, RemoteRole, RemoteService, RemoteTable, RemoteTableId,
    RemoteValue, RemoteWarning, remote_schema, with_remote_events,
};
pub use rtcio::{
    APP_CONTROL, APP_REPLICATION, CONTROL_CHANNEL_ID, GAME_CHANNEL, ItemWrapper, QDMUX_SUFFIX,
    REPLICATION_MAX_CHANNEL, RTCIO_ALPN, RUPP_HEADER_BYTES, RbxTransportJoin,
    RbxTransportJoinError, RtcioClientWire, RtcioHandshakeConfig, RtcioHandshakeStage, RtcioLink,
    RtcioSender, RtcioTransport, RuppEnvelope, TokenAdoption,
};
pub use rupp::{
    ENDPOINT_VALUE_LEN, MAX_HEADER_BYTES, RUPP_MARKER, RuppError, RuppHeader, RuppTransport,
    TAG_ENDPOINT, TAG_TOKEN, TOKEN_VALUE_LEN,
};
pub use session::{
    ChallengePolicy, ClientConfig, ClientEvent, ClientJoinInfo, ClientSession, REJECT_LINGER_MS,
    ServerConfig, ServerEvent, ServerJoinInfo, ServerSession, SessionState, TicketRequest,
    TicketVerdict, TicketVerifier, VerifiedIdentity,
};
pub use transport::{
    Impairment, MAX_DATAGRAM_BYTES, MemoryTransport, ReceivedDatagram, Transport, UdpTransport,
};
pub use visual::{
    SPECIALIZED_PROPERTY_NAMES, VisualError, VisualProperty, VisualQueue, VisualReplica,
    VisualUpdate, schema_with_specialized,
};
