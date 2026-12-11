//! Session messages: handshake, replication batches, remotes and ownership.
//!
//! One message is one frame payload. Message tags come from one registry, and
//! [`Message::lane`] states which lane a message belongs to. Values share the
//! frame's [`NetGraph`].

use std::fmt;

use crate::error::{CodecError, ProtocolError};
use crate::ids::{CallId, NetId};
use crate::value::{Decoder, Encoder, NetGraph, NetValue, RemoteArgs, encode_values_into};
use crate::wire::{Lane, MAX_FRAME_PAYLOAD, Reader, Writer};

/// The protocol major version this crate implements.
pub const PROTOCOL_MAJOR: u16 = 1;
/// The protocol minor version this crate implements.
///
/// Minor `1` adds the client-to-server `CharacterIntent` message. Minor `2`
/// adds the acoustic-absorption field to `PhysicalProperties` values. A peer
/// that negotiated an older minor never sends either addition.
pub const PROTOCOL_MINOR: u16 = 2;
/// The minor version that introduced [`Message::CharacterIntent`].
pub const CHARACTER_INTENT_MINOR: u16 = 1;
/// The minor version that introduced the acoustic-absorption field of a
/// `PhysicalProperties` value.
///
/// A session that negotiated an older minor keeps the five-field
/// `PhysicalProperties` body: the encoder omits the field and the decoder
/// reads the `1.0` default.
pub const PHYSICAL_PROPERTIES_ABSORPTION_MINOR: u16 = 2;
/// The largest burst of character intents one client may send between server
/// receive phases.
pub const CHARACTER_INTENT_BURST: u32 = 16;
/// The character-intent rate the server accepts, in messages per second.
pub const CHARACTER_INTENTS_PER_SECOND: u32 = 240;
/// The version this crate negotiates by default.
pub const PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion {
    major: PROTOCOL_MAJOR,
    minor: PROTOCOL_MINOR,
};

/// A protocol version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtocolVersion {
    /// Incompatible-change number. Peers must agree on the major.
    pub major: u16,
    /// Additive-change number. A peer may speak an older minor.
    pub minor: u16,
}

impl ProtocolVersion {
    /// Creates a version.
    pub const fn new(major: u16, minor: u16) -> Self {
        Self { major, minor }
    }

    /// Checks compatibility with a peer's version.
    pub fn negotiate(
        local: ProtocolVersion,
        peer: ProtocolVersion,
    ) -> Result<ProtocolVersion, ProtocolError> {
        if peer.major != local.major {
            return Err(ProtocolError::IncompatibleVersion {
                client: peer.major,
                server: local.major,
            });
        }
        if peer.minor > local.minor {
            return Err(ProtocolError::NewerMinor {
                client: peer.minor,
                server: local.minor,
            });
        }
        Ok(ProtocolVersion {
            major: peer.major,
            minor: peer.minor,
        })
    }
}

impl Default for ProtocolVersion {
    fn default() -> Self {
        PROTOCOL_VERSION
    }
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}", self.major, self.minor)
    }
}

/// Why the server refused a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RejectCode {
    /// The protocol majors differ.
    IncompatibleVersion,
    /// The hello was malformed or contradicted the session.
    MalformedHandshake,
    /// The server has no capacity for another client.
    ServerFull,
}

impl RejectCode {
    /// The wire byte for this code.
    pub const fn tag(self) -> u8 {
        match self {
            Self::IncompatibleVersion => 1,
            Self::MalformedHandshake => 2,
            Self::ServerFull => 3,
        }
    }

    /// The code for a wire byte, or `None`.
    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::IncompatibleVersion),
            2 => Some(Self::MalformedHandshake),
            3 => Some(Self::ServerFull),
            _ => None,
        }
    }
}

impl fmt::Display for RejectCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::IncompatibleVersion => "incompatible version",
            Self::MalformedHandshake => "malformed handshake",
            Self::ServerFull => "server full",
        })
    }
}

/// The frame `Humanoid.RotationType` names a movement direction in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CharacterRotation {
    /// The direction is world-space or relative to the character.
    #[default]
    MovementRelative,
    /// The direction is relative to the camera yaw.
    CameraRelative,
}

impl CharacterRotation {
    /// The wire byte for this rotation frame.
    pub const fn tag(self) -> u8 {
        match self {
            Self::MovementRelative => 0,
            Self::CameraRelative => 1,
        }
    }

    /// The rotation frame for a wire byte, or `None`.
    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::MovementRelative),
            1 => Some(Self::CameraRelative),
            _ => None,
        }
    }
}

/// One frame of character movement intent from the owning client.
///
/// The message names no character: the server resolves it to the sender's own
/// `Player.Character`, so a client cannot address another player's character.
/// `movement` is a world-space direction whose length is the requested speed
/// fraction; the server clamps it to unit length. `root_yaw` is present only
/// for [`CharacterRotation::CameraRelative`] and asks the server to face the
/// character along that yaw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterIntent {
    /// A monotonically increasing client sequence number. The server drops an
    /// intent whose sequence is not newer than the last accepted one.
    pub sequence: u32,
    /// Requested world-space movement, X, Y and Z.
    pub movement: [f32; 3],
    /// Whether the client wants to jump on this frame.
    pub jump: bool,
    /// The frame the movement and yaw are expressed in.
    pub rotation: CharacterRotation,
    /// The camera yaw the character should face, in radians.
    pub root_yaw: Option<f32>,
}

/// Where a `Create` or `Reparent` places an instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParentRef {
    /// A direct child of the data-model root.
    DataModel,
    /// A child of another instance, by net id.
    Instance(NetId),
    /// Detached.
    Detached,
}

/// The replicated state of one instance.
///
/// The server builds `properties`, `attributes` and `tags` in the sorted order
/// the protocol specifies. The decoder accepts the wire order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstanceState {
    /// Ordinary properties, sorted by name.
    pub properties: Vec<(String, NetValue)>,
    /// Attributes, sorted by name.
    pub attributes: Vec<(String, NetValue)>,
    /// The complete tag set, sorted.
    pub tags: Vec<String>,
}

impl InstanceState {
    /// Builds a state from unsorted parts.
    pub fn from_parts(
        properties: impl IntoIterator<Item = (String, NetValue)>,
        attributes: impl IntoIterator<Item = (String, NetValue)>,
        tags: impl IntoIterator<Item = String>,
    ) -> Self {
        let mut properties: Vec<_> = properties.into_iter().collect();
        properties.sort_by(|left, right| left.0.cmp(&right.0));
        let mut attributes: Vec<_> = attributes.into_iter().collect();
        attributes.sort_by(|left, right| left.0.cmp(&right.0));
        let mut tags: Vec<_> = tags.into_iter().collect();
        tags.sort();
        Self {
            properties,
            attributes,
            tags,
        }
    }
}

/// One operation on the replication lane.
#[derive(Debug, Clone, PartialEq)]
pub enum ReplicationOp {
    /// Create a replica with its initial state and placement parent.
    Create {
        /// The instance's net id.
        id: NetId,
        /// The instance's class.
        class: String,
        /// The placement parent.
        parent: ParentRef,
        /// Initial state.
        state: InstanceState,
    },
    /// Destroy every listed identity in order.
    Destroy {
        /// Net ids in server preorder.
        ids: Vec<NetId>,
    },
    /// Re-parent one replica.
    Reparent {
        /// The instance's net id.
        id: NetId,
        /// The new parent.
        parent: ParentRef,
    },
    /// Set one ordinary property.
    SetProperty {
        /// The instance's net id.
        id: NetId,
        /// The property name.
        name: String,
        /// The latest value.
        value: NetValue,
    },
    /// Set or remove one attribute.
    SetAttribute {
        /// The instance's net id.
        id: NetId,
        /// The attribute name.
        name: String,
        /// The new value; `None` removes the attribute.
        value: Option<NetValue>,
    },
    /// Replace an instance's tag set.
    SetTags {
        /// The instance's net id.
        id: NetId,
        /// The complete sorted tag set.
        tags: Vec<String>,
    },
    /// Re-synchronise an existing replica's state on re-entry.
    Resync {
        /// The instance's net id.
        id: NetId,
        /// The server's current state.
        state: InstanceState,
    },
    /// Announce a network-ownership state.
    Ownership {
        /// The part's net id.
        id: NetId,
        /// The owning client, when one client owns it.
        owner: Option<crate::ids::ClientId>,
        /// Whether the server chooses the owner automatically.
        automatic: bool,
    },
}

/// One session message.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// The client's first frame.
    ClientHello {
        /// The client's protocol version.
        version: ProtocolVersion,
        /// A non-secret handshake tag for logs.
        nonce: u64,
    },
    /// The server's acceptance.
    ServerWelcome {
        /// The negotiated version.
        version: ProtocolVersion,
        /// A unique session id.
        session: u64,
        /// The assigned client id.
        client: u32,
        /// The net id of the client's own player, when one was associated.
        player: Option<NetId>,
    },
    /// The server's refusal.
    ServerReject {
        /// Why the session was refused.
        code: RejectCode,
        /// A human-readable detail.
        detail: String,
    },
    /// The initial snapshot is complete.
    SnapshotComplete,
    /// A batch of replication operations.
    Replication(Vec<ReplicationOp>),
    /// A reliable remote event.
    RemoteEvent {
        /// The remote instance's net id.
        remote: NetId,
        /// The argument tuple.
        args: Vec<NetValue>,
    },
    /// An unreliable remote event.
    UnreliableEvent {
        /// The remote instance's net id.
        remote: NetId,
        /// The argument tuple.
        args: Vec<NetValue>,
    },
    /// One frame of the sending client's character movement intent.
    CharacterIntent(CharacterIntent),
    /// A remote-function invocation.
    RemoteFunctionInvoke {
        /// The invoker's call id.
        call: CallId,
        /// The remote instance's net id.
        remote: NetId,
        /// The argument tuple.
        args: Vec<NetValue>,
    },
    /// A remote-function response.
    RemoteFunctionResult {
        /// The echoed call id.
        call: CallId,
        /// The callback's result.
        result: Result<Vec<NetValue>, String>,
    },
}

impl Message {
    /// The lane this message belongs on.
    pub const fn lane(&self) -> Lane {
        match self {
            Self::ClientHello { .. }
            | Self::ServerWelcome { .. }
            | Self::ServerReject { .. }
            | Self::SnapshotComplete => Lane::Control,
            Self::Replication(_) => Lane::Replication,
            Self::RemoteEvent { .. } => Lane::Event,
            Self::UnreliableEvent { .. } | Self::CharacterIntent(_) => Lane::Unreliable,
            Self::RemoteFunctionInvoke { .. } | Self::RemoteFunctionResult { .. } => Lane::Function,
        }
    }

    /// The message tag.
    pub const fn tag(&self) -> u8 {
        match self {
            Self::ClientHello { .. } => 0x01,
            Self::ServerWelcome { .. } => 0x02,
            Self::ServerReject { .. } => 0x03,
            Self::SnapshotComplete => 0x04,
            Self::Replication(_) => 0x10,
            Self::RemoteEvent { .. } => 0x20,
            Self::UnreliableEvent { .. } => 0x21,
            Self::CharacterIntent(_) => 0x22,
            Self::RemoteFunctionInvoke { .. } => 0x30,
            Self::RemoteFunctionResult { .. } => 0x31,
        }
    }
}

const TAG_HELLO: u8 = 0x01;
const TAG_WELCOME: u8 = 0x02;
const TAG_REJECT: u8 = 0x03;
const TAG_SNAPSHOT_COMPLETE: u8 = 0x04;
const TAG_REPLICATION: u8 = 0x10;
const TAG_REMOTE_EVENT: u8 = 0x20;
const TAG_UNRELIABLE_EVENT: u8 = 0x21;
const TAG_CHARACTER_INTENT: u8 = 0x22;
const TAG_FUNCTION_INVOKE: u8 = 0x30;
const TAG_FUNCTION_RESULT: u8 = 0x31;

const OP_CREATE: u8 = 0x01;
const OP_DESTROY: u8 = 0x02;
const OP_REPARENT: u8 = 0x03;
const OP_SET_PROPERTY: u8 = 0x04;
const OP_SET_ATTRIBUTE: u8 = 0x05;
const OP_SET_TAGS: u8 = 0x06;
const OP_RESYNC: u8 = 0x07;
const OP_OWNERSHIP: u8 = 0x08;

/// Encodes one message at the current protocol minor, using `graph` for any
/// table values.
pub fn encode_message(message: &Message, graph: &NetGraph) -> Result<Vec<u8>, CodecError> {
    encode_message_minor(message, graph, PROTOCOL_MINOR)
}

/// Encodes one message for a session that negotiated `minor`.
///
/// A value introduced after `minor` is never written in its newer form: the
/// five-field `PhysicalProperties` body is used below
/// [`PHYSICAL_PROPERTIES_ABSORPTION_MINOR`].
pub fn encode_message_minor(
    message: &Message,
    graph: &NetGraph,
    minor: u16,
) -> Result<Vec<u8>, CodecError> {
    let mut writer = Writer::new();
    writer.u8(message.tag());
    match message {
        Message::ClientHello { version, nonce } => {
            writer.u16(version.major);
            writer.u16(version.minor);
            writer.u64(*nonce);
        }
        Message::ServerWelcome {
            version,
            session,
            client,
            player,
        } => {
            writer.u16(version.major);
            writer.u16(version.minor);
            writer.u64(*session);
            writer.u32(*client);
            match player {
                Some(id) => {
                    writer.bool(true);
                    writer.u64(id.get());
                }
                None => writer.bool(false),
            }
        }
        Message::ServerReject { code, detail } => {
            writer.u8(code.tag());
            writer.string(detail)?;
        }
        Message::SnapshotComplete => {}
        Message::Replication(ops) => encode_ops_into(ops, graph, &mut writer, minor)?,
        Message::RemoteEvent { remote, args } | Message::UnreliableEvent { remote, args } => {
            writer.u64(remote.get());
            encode_values_into(graph, args, &mut writer, minor)?;
        }
        Message::CharacterIntent(intent) => {
            writer.u32(intent.sequence);
            for component in intent.movement {
                writer.f32(component);
            }
            writer.bool(intent.jump);
            writer.u8(intent.rotation.tag());
            match intent.root_yaw {
                Some(yaw) => {
                    writer.bool(true);
                    writer.f32(yaw);
                }
                None => writer.bool(false),
            }
        }
        Message::RemoteFunctionInvoke { call, remote, args } => {
            writer.u64(call.get());
            writer.u64(remote.get());
            encode_values_into(graph, args, &mut writer, minor)?;
        }
        Message::RemoteFunctionResult { call, result } => {
            writer.u64(call.get());
            match result {
                Ok(values) => {
                    writer.u8(0);
                    encode_values_into(graph, values, &mut writer, minor)?;
                }
                Err(detail) => {
                    writer.u8(1);
                    writer.string(detail)?;
                }
            }
        }
    }
    Ok(writer.into_inner())
}

/// Decodes one message and its table graph at the current protocol minor.
pub fn decode_message(bytes: &[u8]) -> Result<(Message, NetGraph), CodecError> {
    decode_message_minor(bytes, PROTOCOL_MINOR)
}

/// Decodes one message and its table graph for a session that negotiated
/// `minor`.
pub fn decode_message_minor(bytes: &[u8], minor: u16) -> Result<(Message, NetGraph), CodecError> {
    let mut reader = Reader::new(bytes);
    let tag = reader.u8()?;
    let mut decoder = Decoder::new(&mut reader, minor);
    let message = match tag {
        TAG_HELLO => Message::ClientHello {
            version: ProtocolVersion::new(decoder.reader().u16()?, decoder.reader().u16()?),
            nonce: decoder.reader().u64()?,
        },
        TAG_WELCOME => {
            let version = ProtocolVersion::new(decoder.reader().u16()?, decoder.reader().u16()?);
            let session = decoder.reader().u64()?;
            let client = decoder.reader().u32()?;
            let player = if decoder.reader().bool()? {
                let raw = decoder.reader().u64()?;
                Some(NetId::new(raw).ok_or(CodecError::OutOfRange { ty: "NetId" })?)
            } else {
                None
            };
            Message::ServerWelcome {
                version,
                session,
                client,
                player,
            }
        }
        TAG_REJECT => {
            let raw = decoder.reader().u8()?;
            let code = RejectCode::from_tag(raw).ok_or(CodecError::InvalidTag {
                kind: "reject code",
                tag: raw,
            })?;
            Message::ServerReject {
                code,
                detail: decoder.reader().string()?,
            }
        }
        TAG_SNAPSHOT_COMPLETE => Message::SnapshotComplete,
        TAG_REPLICATION => {
            let minor = decoder.minor();
            Message::Replication(decode_ops(decoder.reader(), minor)?)
        }
        TAG_REMOTE_EVENT => {
            let remote = decode_net_id(decoder.reader())?;
            let args = decoder.values()?;
            Message::RemoteEvent { remote, args }
        }
        TAG_UNRELIABLE_EVENT => {
            let remote = decode_net_id(decoder.reader())?;
            let args = decoder.values()?;
            Message::UnreliableEvent { remote, args }
        }
        TAG_CHARACTER_INTENT => {
            let sequence = decoder.reader().u32()?;
            let movement = [
                decoder.reader().f32()?,
                decoder.reader().f32()?,
                decoder.reader().f32()?,
            ];
            let jump = decoder.reader().bool()?;
            let raw_rotation = decoder.reader().u8()?;
            let rotation =
                CharacterRotation::from_tag(raw_rotation).ok_or(CodecError::InvalidTag {
                    kind: "character rotation",
                    tag: raw_rotation,
                })?;
            let root_yaw = if decoder.reader().bool()? {
                Some(decoder.reader().f32()?)
            } else {
                None
            };
            Message::CharacterIntent(CharacterIntent {
                sequence,
                movement,
                jump,
                rotation,
                root_yaw,
            })
        }
        TAG_FUNCTION_INVOKE => {
            let call = CallId::new(decoder.reader().u64()?);
            let remote = decode_net_id(decoder.reader())?;
            let args = decoder.values()?;
            Message::RemoteFunctionInvoke { call, remote, args }
        }
        TAG_FUNCTION_RESULT => {
            let call = CallId::new(decoder.reader().u64()?);
            let status = decoder.reader().u8()?;
            let result = match status {
                0 => Ok(decoder.values()?),
                1 => Err(decoder.reader().string()?),
                other => {
                    return Err(CodecError::InvalidTag {
                        kind: "function result",
                        tag: other,
                    });
                }
            };
            Message::RemoteFunctionResult { call, result }
        }
        other => {
            return Err(CodecError::InvalidTag {
                kind: "message",
                tag: other,
            });
        }
    };
    let graph = decoder.finish();
    reader.finish()?;
    Ok((message, graph))
}

fn decode_net_id(reader: &mut Reader<'_>) -> Result<NetId, CodecError> {
    let raw = reader.u64()?;
    NetId::new(raw).ok_or(CodecError::OutOfRange { ty: "NetId" })
}

fn encode_ops_into(
    ops: &[ReplicationOp],
    graph: &NetGraph,
    writer: &mut Writer,
    minor: u16,
) -> Result<(), CodecError> {
    if ops.len() > crate::value::MAX_TABLE_ENTRIES {
        return Err(CodecError::LimitExceeded {
            limit: "replication operations",
        });
    }
    writer.count(ops.len())?;
    for op in ops {
        encode_op_into(op, graph, writer, minor)?;
    }
    Ok(())
}

fn encode_op_into(
    op: &ReplicationOp,
    graph: &NetGraph,
    writer: &mut Writer,
    minor: u16,
) -> Result<(), CodecError> {
    match op {
        ReplicationOp::Create {
            id,
            class,
            parent,
            state,
        } => {
            writer.u8(OP_CREATE);
            writer.u64(id.get());
            writer.string(class)?;
            encode_parent(writer, *parent);
            encode_state(writer, graph, state, minor)?;
        }
        ReplicationOp::Destroy { ids } => {
            writer.u8(OP_DESTROY);
            if ids.len() > crate::value::MAX_TABLE_ENTRIES {
                return Err(CodecError::LimitExceeded {
                    limit: "destroy set",
                });
            }
            writer.count(ids.len())?;
            for id in ids {
                writer.u64(id.get());
            }
        }
        ReplicationOp::Reparent { id, parent } => {
            writer.u8(OP_REPARENT);
            writer.u64(id.get());
            encode_parent(writer, *parent);
        }
        ReplicationOp::SetProperty { id, name, value } => {
            writer.u8(OP_SET_PROPERTY);
            writer.u64(id.get());
            writer.string(name)?;
            Encoder::new(graph, writer, minor).value(value, 0)?;
        }
        ReplicationOp::SetAttribute { id, name, value } => {
            writer.u8(OP_SET_ATTRIBUTE);
            writer.u64(id.get());
            writer.string(name)?;
            match value {
                Some(value) => {
                    writer.bool(true);
                    Encoder::new(graph, writer, minor).value(value, 0)?;
                }
                None => writer.bool(false),
            }
        }
        ReplicationOp::SetTags { id, tags } => {
            writer.u8(OP_SET_TAGS);
            writer.u64(id.get());
            if tags.len() > crate::value::MAX_TABLE_ENTRIES {
                return Err(CodecError::LimitExceeded { limit: "tag set" });
            }
            writer.count(tags.len())?;
            for tag in tags {
                writer.string(tag)?;
            }
        }
        ReplicationOp::Resync { id, state } => {
            writer.u8(OP_RESYNC);
            writer.u64(id.get());
            encode_state(writer, graph, state, minor)?;
        }
        ReplicationOp::Ownership {
            id,
            owner,
            automatic,
        } => {
            writer.u8(OP_OWNERSHIP);
            writer.u64(id.get());
            match owner {
                Some(owner) => {
                    writer.bool(true);
                    writer.u32(owner.get());
                }
                None => writer.bool(false),
            }
            writer.bool(*automatic);
        }
    }
    Ok(())
}

fn encode_parent(writer: &mut Writer, parent: ParentRef) {
    match parent {
        ParentRef::DataModel => writer.u8(0),
        ParentRef::Instance(id) => {
            writer.u8(1);
            writer.u64(id.get());
        }
        ParentRef::Detached => writer.u8(2),
    }
}

fn decode_parent(reader: &mut Reader<'_>) -> Result<ParentRef, CodecError> {
    Ok(match reader.u8()? {
        0 => ParentRef::DataModel,
        1 => ParentRef::Instance(decode_net_id(reader)?),
        2 => ParentRef::Detached,
        tag => {
            return Err(CodecError::InvalidTag {
                kind: "parent",
                tag,
            });
        }
    })
}

fn encode_state(
    writer: &mut Writer,
    graph: &NetGraph,
    state: &InstanceState,
    minor: u16,
) -> Result<(), CodecError> {
    if state.properties.len() > crate::value::MAX_TABLE_ENTRIES
        || state.attributes.len() > crate::value::MAX_TABLE_ENTRIES
        || state.tags.len() > crate::value::MAX_TABLE_ENTRIES
    {
        return Err(CodecError::LimitExceeded {
            limit: "instance state",
        });
    }
    writer.count(state.properties.len())?;
    for (name, value) in &state.properties {
        writer.string(name)?;
        Encoder::new(graph, writer, minor).value(value, 0)?;
    }
    writer.count(state.attributes.len())?;
    for (name, value) in &state.attributes {
        writer.string(name)?;
        Encoder::new(graph, writer, minor).value(value, 0)?;
    }
    writer.count(state.tags.len())?;
    for tag in &state.tags {
        writer.string(tag)?;
    }
    Ok(())
}

fn decode_state(decoder: &mut Decoder<'_, '_>) -> Result<InstanceState, CodecError> {
    let minor = decoder.minor();
    let property_count = decoder.reader().count(crate::value::MAX_TABLE_ENTRIES)?;
    let mut properties = Vec::with_capacity(property_count.min(1024));
    for _ in 0..property_count {
        let name = decoder.reader().string()?;
        // Each property value is its own encoding scope, so its table
        // numbering restarts at zero.
        let value = Decoder::new(decoder.reader(), minor).value(0)?;
        properties.push((name, value));
    }
    let attribute_count = decoder.reader().count(crate::value::MAX_TABLE_ENTRIES)?;
    let mut attributes = Vec::with_capacity(attribute_count.min(1024));
    for _ in 0..attribute_count {
        let name = decoder.reader().string()?;
        let value = Decoder::new(decoder.reader(), minor).value(0)?;
        attributes.push((name, value));
    }
    let tag_count = decoder.reader().count(crate::value::MAX_TABLE_ENTRIES)?;
    let mut tags = Vec::with_capacity(tag_count.min(1024));
    for _ in 0..tag_count {
        tags.push(decoder.reader().string()?);
    }
    Ok(InstanceState {
        properties,
        attributes,
        tags,
    })
}

fn decode_ops(reader: &mut Reader<'_>, minor: u16) -> Result<Vec<ReplicationOp>, CodecError> {
    let count = reader.count(crate::value::MAX_TABLE_ENTRIES)?;
    let mut ops = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        let mut decoder = Decoder::new(reader, minor);
        let op = decode_op(&mut decoder)?;
        ops.push(op);
    }
    Ok(ops)
}

fn decode_op(decoder: &mut Decoder<'_, '_>) -> Result<ReplicationOp, CodecError> {
    let tag = decoder.reader().u8()?;
    Ok(match tag {
        OP_CREATE => ReplicationOp::Create {
            id: decode_net_id(decoder.reader())?,
            class: decoder.reader().string()?,
            parent: decode_parent(decoder.reader())?,
            state: decode_state(decoder)?,
        },
        OP_DESTROY => {
            let count = decoder.reader().count(crate::value::MAX_TABLE_ENTRIES)?;
            let mut ids = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                ids.push(decode_net_id(decoder.reader())?);
            }
            ReplicationOp::Destroy { ids }
        }
        OP_REPARENT => ReplicationOp::Reparent {
            id: decode_net_id(decoder.reader())?,
            parent: decode_parent(decoder.reader())?,
        },
        OP_SET_PROPERTY => ReplicationOp::SetProperty {
            id: decode_net_id(decoder.reader())?,
            name: decoder.reader().string()?,
            value: decoder.value(0)?,
        },
        OP_SET_ATTRIBUTE => {
            let id = decode_net_id(decoder.reader())?;
            let name = decoder.reader().string()?;
            let value = if decoder.reader().bool()? {
                Some(decoder.value(0)?)
            } else {
                None
            };
            ReplicationOp::SetAttribute { id, name, value }
        }
        OP_SET_TAGS => {
            let id = decode_net_id(decoder.reader())?;
            let count = decoder.reader().count(crate::value::MAX_TABLE_ENTRIES)?;
            let mut tags = Vec::with_capacity(count.min(1024));
            for _ in 0..count {
                tags.push(decoder.reader().string()?);
            }
            ReplicationOp::SetTags { id, tags }
        }
        OP_RESYNC => ReplicationOp::Resync {
            id: decode_net_id(decoder.reader())?,
            state: decode_state(decoder)?,
        },
        OP_OWNERSHIP => {
            let id = decode_net_id(decoder.reader())?;
            let owner = if decoder.reader().bool()? {
                let raw = decoder.reader().u32()?;
                Some(
                    crate::ids::ClientId::new(raw)
                        .ok_or(CodecError::OutOfRange { ty: "ClientId" })?,
                )
            } else {
                None
            };
            let automatic = decoder.reader().bool()?;
            ReplicationOp::Ownership {
                id,
                owner,
                automatic,
            }
        }
        other => {
            return Err(CodecError::InvalidTag {
                kind: "replication operation",
                tag: other,
            });
        }
    })
}

/// Encodes a replication batch into one or more message payloads.
///
/// Each returned payload is one `Replication` message that fits
/// [`MAX_FRAME_PAYLOAD`]. A single operation that does not fit returns
/// [`CodecError::LengthTooLong`].
pub fn encode_replication_frames(
    graph: &NetGraph,
    ops: &[ReplicationOp],
) -> Result<Vec<Vec<u8>>, CodecError> {
    encode_replication_frames_minor(graph, ops, PROTOCOL_MINOR)
}

/// Encodes a replication batch for a session that negotiated `minor`.
///
/// Each returned payload is one `Replication` message that fits
/// [`MAX_FRAME_PAYLOAD`]. A single operation that does not fit returns
/// [`CodecError::LengthTooLong`].
pub fn encode_replication_frames_minor(
    graph: &NetGraph,
    ops: &[ReplicationOp],
    minor: u16,
) -> Result<Vec<Vec<u8>>, CodecError> {
    if ops.is_empty() {
        return Ok(Vec::new());
    }
    let mut encoded_ops = Vec::with_capacity(ops.len());
    for op in ops {
        let mut writer = Writer::new();
        encode_op_into(op, graph, &mut writer, minor)?;
        encoded_ops.push(writer.into_inner());
    }
    let mut frames = Vec::new();
    let mut group: Vec<&[u8]> = Vec::new();
    let mut group_size = 1 + 4;
    for op in &encoded_ops {
        if op.len() + 1 + 4 > MAX_FRAME_PAYLOAD {
            return Err(CodecError::LengthTooLong {
                length: op.len() + 1 + 4,
                limit: MAX_FRAME_PAYLOAD,
            });
        }
        if group_size + op.len() > MAX_FRAME_PAYLOAD
            || group.len() >= crate::value::MAX_TABLE_ENTRIES
        {
            frames.push(encode_op_group(&group));
            group.clear();
            group_size = 1 + 4;
        }
        group.push(op);
        group_size += op.len();
    }
    if !group.is_empty() {
        frames.push(encode_op_group(&group));
    }
    Ok(frames)
}

fn encode_op_group(ops: &[&[u8]]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(1 + 4 + ops.iter().map(|op| op.len()).sum::<usize>());
    payload.push(TAG_REPLICATION);
    payload.extend_from_slice(&(ops.len() as u32).to_le_bytes());
    for op in ops {
        payload.extend_from_slice(op);
    }
    payload
}

/// Wraps a decoded argument tuple.
pub fn decoded_args(graph: NetGraph, values: Vec<NetValue>) -> RemoteArgs {
    RemoteArgs { graph, values }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(message: Message) -> Message {
        let bytes = encode_message(&message, &NetGraph::new()).expect("encode");
        let (decoded, graph) = decode_message(&bytes).expect("decode");
        assert!(graph.is_empty());
        decoded
    }

    #[test]
    fn handshake_messages_round_trip() {
        let hello = Message::ClientHello {
            version: PROTOCOL_VERSION,
            nonce: 7,
        };
        assert_eq!(round_trip(hello.clone()), hello);
        let welcome = Message::ServerWelcome {
            version: PROTOCOL_VERSION,
            session: 99,
            client: 3,
            player: NetId::new(4),
        };
        assert_eq!(round_trip(welcome.clone()), welcome);
        let reject = Message::ServerReject {
            code: RejectCode::IncompatibleVersion,
            detail: "bad major".to_owned(),
        };
        assert_eq!(round_trip(reject.clone()), reject);
        assert_eq!(
            round_trip(Message::SnapshotComplete),
            Message::SnapshotComplete
        );
    }

    #[test]
    fn replication_operations_round_trip() {
        let id = NetId::new(5).expect("nonzero");
        let ops = vec![
            ReplicationOp::Create {
                id,
                class: "Part".to_owned(),
                parent: ParentRef::DataModel,
                state: InstanceState::from_parts(
                    [("Name".to_owned(), NetValue::String(b"Crate".to_vec()))],
                    [("Power".to_owned(), NetValue::Number(42.0))],
                    ["Charged".to_owned()],
                ),
            },
            ReplicationOp::SetProperty {
                id,
                name: "Color".to_owned(),
                value: NetValue::Datatype(crate::value::Datatype::Color3(rbx_math::Color3::new(
                    1.0, 0.0, 0.0,
                ))),
            },
            ReplicationOp::Reparent {
                id,
                parent: ParentRef::Instance(id),
            },
            ReplicationOp::Destroy { ids: vec![id] },
            ReplicationOp::Ownership {
                id,
                owner: Some(crate::ids::ClientId::new(2).expect("nonzero")),
                automatic: false,
            },
        ];
        let message = Message::Replication(ops.clone());
        assert_eq!(round_trip(message), Message::Replication(ops));
    }

    #[test]
    fn character_intent_round_trips() {
        let intent = Message::CharacterIntent(CharacterIntent {
            sequence: 17,
            movement: [0.0, 0.0, -1.0],
            jump: true,
            rotation: CharacterRotation::CameraRelative,
            root_yaw: Some(std::f32::consts::FRAC_PI_2),
        });
        assert_eq!(round_trip(intent.clone()), intent);
        let movement_only = Message::CharacterIntent(CharacterIntent {
            sequence: 18,
            movement: [0.5, 0.0, -0.5],
            jump: false,
            rotation: CharacterRotation::MovementRelative,
            root_yaw: None,
        });
        assert_eq!(round_trip(movement_only.clone()), movement_only);
    }

    #[test]
    fn character_intent_rejects_an_unknown_rotation_frame() {
        let mut bytes = encode_message(
            &Message::CharacterIntent(CharacterIntent {
                sequence: 1,
                movement: [0.0, 0.0, 0.0],
                jump: false,
                rotation: CharacterRotation::MovementRelative,
                root_yaw: None,
            }),
            &NetGraph::new(),
        )
        .expect("encode");
        // The tag is followed by the sequence, three f32 components, the jump
        // flag and then the rotation byte.
        bytes[1 + 4 + 12 + 1] = 9;
        assert!(matches!(
            decode_message(&bytes),
            Err(CodecError::InvalidTag {
                kind: "character rotation",
                tag: 9
            })
        ));
    }

    #[test]
    fn function_result_round_trips_both_kinds() {
        let call = CallId::new(8);
        let ok = Message::RemoteFunctionResult {
            call,
            result: Ok(vec![NetValue::Number(1.0), NetValue::Nil]),
        };
        assert_eq!(round_trip(ok.clone()), ok);
        let error = Message::RemoteFunctionResult {
            call,
            result: Err("boom".to_owned()),
        };
        assert_eq!(round_trip(error.clone()), error);
    }

    #[test]
    fn replication_frames_split_on_the_limit() {
        let big = "x".repeat(MAX_FRAME_PAYLOAD * 3 / 4 - 64);
        let big2 = "y".repeat(MAX_FRAME_PAYLOAD * 3 / 4 - 64);
        let ops = vec![
            ReplicationOp::SetProperty {
                id: NetId::new(1).expect("nonzero"),
                name: "Name".to_owned(),
                value: NetValue::String(big.into_bytes()),
            },
            ReplicationOp::SetProperty {
                id: NetId::new(1).expect("nonzero"),
                name: "Other".to_owned(),
                value: NetValue::String(big2.into_bytes()),
            },
        ];
        let frames = encode_replication_frames(&NetGraph::new(), &ops).expect("split");
        assert_eq!(frames.len(), 2);
        for frame in frames {
            assert!(frame.len() <= MAX_FRAME_PAYLOAD);
        }
    }

    #[test]
    fn version_negotiation() {
        let local = PROTOCOL_VERSION;
        assert_eq!(
            ProtocolVersion::negotiate(local, ProtocolVersion::new(1, 0)),
            Ok(ProtocolVersion::new(1, 0))
        );
        assert!(ProtocolVersion::negotiate(local, ProtocolVersion::new(2, 0)).is_err());
        assert_eq!(
            ProtocolVersion::negotiate(local, ProtocolVersion::new(1, 1)),
            Ok(ProtocolVersion::new(1, 1))
        );
        assert_eq!(
            ProtocolVersion::negotiate(local, ProtocolVersion::new(1, 2)),
            Ok(ProtocolVersion::new(1, 2))
        );
        assert!(ProtocolVersion::negotiate(local, ProtocolVersion::new(1, 3)).is_err());
    }
}
