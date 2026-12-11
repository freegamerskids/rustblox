//! The `ID_PHYSICS` (`0x85`) body and its `ID_TIMESTAMP` (`0x1B`) wrapper.
//!
//! `0x85` is a sequence of per-assembly entries. The client-to-server form
//! carries the sender's current state; the server-to-client form carries a
//! short history for interpolation and optional child bodies. The formats are
//! those of `docs/spec/net-application-roblox.md` section 12.3.
//!
//! # Ambiguous terminators
//!
//! Section 12.3 says both the entry list and a server child list end at a
//! null referent, and vector T12 contains exactly one trailing null for a
//! body whose "children list present" bit is clear. This implementation
//! therefore reads the child-list null as the packet terminator when no bytes
//! follow it, and writes no second null. A server body that sets the
//! "no children" bit has no child list, so the encoder appends an explicit
//! packet terminator after the last such body. This reading is `[INFERENCE]`.

use rbx_math::{CFrame, Vector3};
use rbx_raknet::wire::{Reader, Writer};

use super::PhysicsError;
use super::error::PhysicsLimits;
use super::quant::{self, Motor};
use crate::roblox::messages::Referent;

/// The top-level physics message id.
pub const ID_PHYSICS: u8 = 0x85;
/// The timestamp wrapper id used around physics messages.
pub const ID_TIMESTAMP: u8 = 0x1B;
/// Flag bit: a child-body list is absent.
pub const FLAG_NO_CHILDREN: u8 = 0x20;
/// The unknown flag bits the spec leaves open.
pub const FLAG_UNKNOWN_MASK: u8 = 0xC0;

/// One documented `HumanoidStateType` value, or an unnamed ordinal.
///
/// The low five bits of every physics entry carry this value. Ordinals 9 and
/// 17 are historically unused; ordinals 19-31 have no public name. They are
/// preserved as [`HumanoidState::Unknown`] so a peer can still be forward
/// compatible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HumanoidState {
    /// Falling down (0).
    FallingDown,
    /// Ragdoll (1).
    Ragdoll,
    /// Getting up (2).
    GettingUp,
    /// Jumping (3).
    Jumping,
    /// Swimming (4).
    Swimming,
    /// Freefall (5).
    Freefall,
    /// Flying (6).
    Flying,
    /// Landed (7).
    Landed,
    /// Running (8).
    Running,
    /// Running without physics (10).
    RunningNoPhysics,
    /// Strafing without physics (11).
    StrafingNoPhysics,
    /// Climbing (12).
    Climbing,
    /// Seated (13).
    Seated,
    /// Platform standing (14).
    PlatformStanding,
    /// Dead (15).
    Dead,
    /// Physics (16).
    Physics,
    /// None (18).
    None,
    /// An unused, unnamed or future ordinal in `0..=31`.
    Unknown(u8),
}

impl HumanoidState {
    /// The five-bit wire ordinal.
    pub const fn ordinal(self) -> u8 {
        match self {
            Self::FallingDown => 0,
            Self::Ragdoll => 1,
            Self::GettingUp => 2,
            Self::Jumping => 3,
            Self::Swimming => 4,
            Self::Freefall => 5,
            Self::Flying => 6,
            Self::Landed => 7,
            Self::Running => 8,
            Self::RunningNoPhysics => 10,
            Self::StrafingNoPhysics => 11,
            Self::Climbing => 12,
            Self::Seated => 13,
            Self::PlatformStanding => 14,
            Self::Dead => 15,
            Self::Physics => 16,
            Self::None => 18,
            Self::Unknown(value) => value & 0x1F,
        }
    }

    /// Maps the low five bits of a physics flags byte.
    pub const fn from_ordinal(value: u8) -> Self {
        match value & 0x1F {
            0 => Self::FallingDown,
            1 => Self::Ragdoll,
            2 => Self::GettingUp,
            3 => Self::Jumping,
            4 => Self::Swimming,
            5 => Self::Freefall,
            6 => Self::Flying,
            7 => Self::Landed,
            8 => Self::Running,
            10 => Self::RunningNoPhysics,
            11 => Self::StrafingNoPhysics,
            12 => Self::Climbing,
            13 => Self::Seated,
            14 => Self::PlatformStanding,
            15 => Self::Dead,
            16 => Self::Physics,
            18 => Self::None,
            other => Self::Unknown(other),
        }
    }
}

/// The per-body motion payload: transform, velocities and platform child.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicsFrame {
    /// The assembly root's world transform.
    pub cframe: CFrame,
    /// Linear velocity in studs per second.
    pub linear_velocity: Vector3,
    /// Angular velocity in radians per second.
    pub angular_velocity: Vector3,
    /// The platform this body stands on, when any.
    pub platform_child: Option<Referent>,
}

impl PhysicsFrame {
    /// A frame with no platform child and zero velocities.
    pub const fn at(cframe: CFrame) -> Self {
        Self {
            cframe,
            linear_velocity: Vector3::ZERO,
            angular_velocity: Vector3::ZERO,
            platform_child: None,
        }
    }

    /// A frame with the given transform and velocities.
    pub const fn new(cframe: CFrame, linear_velocity: Vector3, angular_velocity: Vector3) -> Self {
        Self {
            cframe,
            linear_velocity,
            angular_velocity,
            platform_child: None,
        }
    }
}

/// One server-to-client history sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HistoryFrame {
    /// Seconds since the previous sample.
    pub interval: f32,
    /// The motion at that sample.
    pub frame: PhysicsFrame,
}

impl HistoryFrame {
    /// A sample with `interval` seconds since the previous one.
    pub const fn new(interval: f32, frame: PhysicsFrame) -> Self {
        Self { interval, frame }
    }
}

/// A client-to-server body.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientBody {
    /// The assembly root.
    pub referent: Referent,
    /// The sender's humanoid state.
    pub humanoid_state: HumanoidState,
    /// Motor transforms.
    pub motors: Vec<Motor>,
    /// The current motion.
    pub frame: PhysicsFrame,
    /// Bits 6-7 of the flags byte, carried unchanged.
    pub unknown_flags: u8,
}

/// A child body attached to a server body.
#[derive(Debug, Clone, PartialEq)]
pub struct ChildBody {
    /// The child part.
    pub referent: Referent,
    /// Motor transforms.
    pub motors: Vec<Motor>,
    /// The child's motion.
    pub frame: PhysicsFrame,
}

impl ChildBody {
    /// A child with no motors.
    pub fn new(referent: Referent, frame: PhysicsFrame) -> Self {
        Self {
            referent,
            motors: Vec::new(),
            frame,
        }
    }
}

/// A server-to-client body.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerBody {
    /// The assembly root.
    pub referent: Referent,
    /// The sender's humanoid state.
    pub humanoid_state: HumanoidState,
    /// Motor transforms for the root.
    pub motors: Vec<Motor>,
    /// The movement history, oldest first. The last sample is current.
    pub history: Vec<HistoryFrame>,
    /// Child bodies of the same assembly.
    pub children: Vec<ChildBody>,
    /// When true, flag bit 5 is set and no child list follows.
    pub omit_child_list: bool,
    /// Bits 6-7 of the flags byte, carried unchanged.
    pub unknown_flags: u8,
}

impl ServerBody {
    /// A body with no motors, history or children.
    ///
    /// The empty child list is still written because section 12.3's T12
    /// vector carries it.
    pub fn new(referent: Referent, humanoid_state: HumanoidState) -> Self {
        Self {
            referent,
            humanoid_state,
            motors: Vec::new(),
            history: Vec::new(),
            children: Vec::new(),
            omit_child_list: false,
            unknown_flags: 0,
        }
    }

    /// The newest history sample, if any.
    pub fn latest(&self) -> Option<PhysicsFrame> {
        self.history.last().map(|sample| sample.frame)
    }
}

/// The payload of one `0x85` message.
#[derive(Debug, Clone, PartialEq)]
pub enum PhysicsPacket {
    /// Client-to-server current state.
    Client(Vec<ClientBody>),
    /// Server-to-client history and children.
    Server(Vec<ServerBody>),
}

/// The direction a physics packet travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicsDirection {
    /// The client uploads assemblies it owns.
    ClientToServer,
    /// The server broadcasts authoritative state.
    ServerToClient,
}

/// A `0x1B` wrapper timestamp.
///
/// The two fields are opaque. Senders in the wild may emit one or two; the
/// second is preserved only to re-encode the same shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsTimestamp {
    /// The first timestamp word.
    pub first: u64,
    /// The second timestamp word, when the sender wrote two.
    pub second: Option<u64>,
}

/// One physics application message, with or without its timestamp wrapper.
#[derive(Debug, Clone, PartialEq)]
pub struct PhysicsMessage {
    /// The wrapper, when the message carried `0x1B`.
    pub timestamp: Option<PhysicsTimestamp>,
    /// The physics payload.
    pub packet: PhysicsPacket,
}

impl PhysicsPacket {
    /// The direction this value encodes.
    pub fn direction(&self) -> PhysicsDirection {
        match self {
            Self::Client(_) => PhysicsDirection::ClientToServer,
            Self::Server(_) => PhysicsDirection::ServerToClient,
        }
    }

    /// Encodes the body without the `0x85` id.
    ///
    /// # Errors
    ///
    /// Returns a typed error for a null body referent, a count above the
    /// limits, a non-finite float or an out-of-range quantised value.
    pub fn encode_body(&self, limits: &PhysicsLimits) -> Result<Vec<u8>, PhysicsError> {
        let mut writer = Writer::new();
        match self {
            Self::Client(bodies) => {
                check_count(bodies.len(), limits.max_bodies, "physics bodies")?;
                for body in bodies {
                    encode_client_body(body, limits, &mut writer)?;
                }
                writer.u8(0);
            }
            Self::Server(bodies) => {
                check_count(bodies.len(), limits.max_bodies, "physics bodies")?;
                for body in bodies {
                    encode_server_body(body, limits, &mut writer)?;
                }
                match bodies.last() {
                    // The child-list null already terminated the packet.
                    Some(body) if !body.omit_child_list => {}
                    _ => {
                        writer.u8(0);
                    }
                }
            }
        }
        Ok(writer.into_inner())
    }

    /// Encodes a complete message: `0x85` followed by the body.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`PhysicsPacket::encode_body`] and
    /// [`PhysicsError::LimitExceeded`] when the message is over the byte cap.
    pub fn encode_message(&self, limits: &PhysicsLimits) -> Result<Vec<u8>, PhysicsError> {
        PhysicsMessage {
            timestamp: None,
            packet: self.clone(),
        }
        .encode(limits)
    }

    /// Decodes a body without the `0x85` id.
    ///
    /// # Errors
    ///
    /// Returns a typed error for a truncated field, an over-limit count, a
    /// non-finite interval or a malformed referent.
    pub fn decode_body(
        body: &[u8],
        direction: PhysicsDirection,
        limits: &PhysicsLimits,
    ) -> Result<Self, PhysicsError> {
        let mut reader = Reader::new(body);
        match direction {
            PhysicsDirection::ClientToServer => {
                let mut bodies = Vec::new();
                loop {
                    let referent = Referent::decode(&mut reader)?;
                    if referent.is_null() {
                        break;
                    }
                    check_count(bodies.len() + 1, limits.max_bodies, "physics bodies")?;
                    bodies.push(decode_client_body(&mut reader, limits, referent)?);
                }
                if !reader.is_empty() {
                    return Err(PhysicsError::InvalidField("physics trailing bytes"));
                }
                Ok(Self::Client(bodies))
            }
            PhysicsDirection::ServerToClient => {
                let mut bodies = Vec::new();
                loop {
                    if reader.is_empty() {
                        break;
                    }
                    let referent = Referent::decode(&mut reader)?;
                    if referent.is_null() {
                        break;
                    }
                    check_count(bodies.len() + 1, limits.max_bodies, "physics bodies")?;
                    bodies.push(decode_server_body(&mut reader, limits, referent)?);
                }
                if !reader.is_empty() {
                    return Err(PhysicsError::InvalidField("physics trailing bytes"));
                }
                Ok(Self::Server(bodies))
            }
        }
    }

    /// Decodes a complete `0x85` message without a timestamp wrapper.
    ///
    /// # Errors
    ///
    /// Returns [`PhysicsError::UnexpectedId`] for another id and the same
    /// errors as [`PhysicsPacket::decode_body`].
    pub fn decode_message(
        message: &[u8],
        direction: PhysicsDirection,
        limits: &PhysicsLimits,
    ) -> Result<Self, PhysicsError> {
        PhysicsMessage::decode(message, direction, limits).map(|message| message.packet)
    }
}

impl PhysicsMessage {
    /// Wraps one packet without a timestamp.
    pub fn new(packet: PhysicsPacket) -> Self {
        Self {
            timestamp: None,
            packet,
        }
    }

    /// Wraps one packet in a `0x1B` timestamp.
    pub fn timestamped(packet: PhysicsPacket, timestamp: PhysicsTimestamp) -> Self {
        Self {
            timestamp: Some(timestamp),
            packet,
        }
    }

    /// Encodes the full application message.
    ///
    /// # Errors
    ///
    /// Returns a typed body error or a byte cap error.
    pub fn encode(&self, limits: &PhysicsLimits) -> Result<Vec<u8>, PhysicsError> {
        let body = self.packet.encode_body(limits)?;
        let prefix = match &self.timestamp {
            Some(timestamp) => 1 + 8 + if timestamp.second.is_some() { 8 } else { 0 } + 1,
            None => 1,
        };
        let total = prefix + body.len();
        if total > limits.max_message_bytes {
            return Err(PhysicsError::LimitExceeded {
                field: "physics message",
                limit: limits.max_message_bytes,
            });
        }
        let mut writer = Writer::with_capacity(total);
        if let Some(timestamp) = &self.timestamp {
            writer.u8(ID_TIMESTAMP).u64_be(timestamp.first);
            if let Some(second) = timestamp.second {
                writer.u64_be(second);
            }
            writer.u8(ID_PHYSICS);
        } else {
            writer.u8(ID_PHYSICS);
        }
        writer.bytes(&body);
        Ok(writer.into_inner())
    }

    /// Decodes a bare `0x85` message or one wrapped in `0x1B`.
    ///
    /// A one-timestamp wrapper is recognised when the byte after the first
    /// `u64` is `0x85`; otherwise a two-timestamp wrapper is tried. This is
    /// the heuristic of `docs/spec/net-application-roblox.md` section 15 Q22
    /// and remains `[INFERENCE]` when a second timestamp's first byte happens
    /// to equal `0x85`.
    ///
    /// # Errors
    ///
    /// Returns [`PhysicsError::UnexpectedId`] when neither form matches and
    /// the same field errors as [`PhysicsPacket::decode_body`].
    pub fn decode(
        message: &[u8],
        direction: PhysicsDirection,
        limits: &PhysicsLimits,
    ) -> Result<Self, PhysicsError> {
        if message.len() > limits.max_message_bytes {
            return Err(PhysicsError::LimitExceeded {
                field: "physics message",
                limit: limits.max_message_bytes,
            });
        }
        let Some((&id, rest)) = message.split_first() else {
            return Err(PhysicsError::Truncated {
                needed: 1,
                remaining: 0,
            });
        };
        match id {
            ID_PHYSICS => Ok(Self {
                timestamp: None,
                packet: PhysicsPacket::decode_body(rest, direction, limits)?,
            }),
            ID_TIMESTAMP => {
                if rest.len() < 9 {
                    return Err(PhysicsError::Truncated {
                        needed: 9,
                        remaining: rest.len(),
                    });
                }
                let first = u64::from_be_bytes(rest[..8].try_into().map_err(|_| {
                    PhysicsError::Truncated {
                        needed: 8,
                        remaining: rest.len(),
                    }
                })?);
                if rest.get(8) == Some(&ID_PHYSICS) {
                    return Ok(Self {
                        timestamp: Some(PhysicsTimestamp {
                            first,
                            second: None,
                        }),
                        packet: PhysicsPacket::decode_body(&rest[9..], direction, limits)?,
                    });
                }
                if rest.len() >= 17 && rest.get(16) == Some(&ID_PHYSICS) {
                    let second = u64::from_be_bytes(rest[8..16].try_into().map_err(|_| {
                        PhysicsError::Truncated {
                            needed: 8,
                            remaining: rest.len(),
                        }
                    })?);
                    return Ok(Self {
                        timestamp: Some(PhysicsTimestamp {
                            first,
                            second: Some(second),
                        }),
                        packet: PhysicsPacket::decode_body(&rest[17..], direction, limits)?,
                    });
                }
                Err(PhysicsError::InvalidField("timestamp wrapper"))
            }
            other => Err(PhysicsError::UnexpectedId {
                expected: ID_PHYSICS,
                found: other,
            }),
        }
    }
}

/// One server physics snapshot.
///
/// The struct is wire-shaped: the physics subsystem owns simulation and hands
/// the host a set of assembly states. The host broadcasts it through
/// [`PhysicsSnapshot::encode_packets`] and an unreliable session send.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhysicsSnapshot {
    /// The assemblies, in send order.
    pub bodies: Vec<ServerBody>,
}

impl PhysicsSnapshot {
    /// An empty snapshot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds one assembly.
    pub fn push(&mut self, body: ServerBody) {
        self.bodies.push(body);
    }

    /// Encodes the snapshot as one or more complete `0x85` messages.
    ///
    /// Bodies are never split; a body that alone exceeds the byte cap is a
    /// typed error. A batch ends after the body that would cross the cap.
    ///
    /// # Errors
    ///
    /// Returns the body and message caps as typed errors.
    pub fn encode_packets(&self, limits: &PhysicsLimits) -> Result<Vec<Vec<u8>>, PhysicsError> {
        if self.bodies.is_empty() {
            return Ok(Vec::new());
        }
        let body_cap = limits.max_message_bytes.saturating_sub(1);
        let mut packets = Vec::new();
        let mut current = Writer::new();
        let mut last_omit = false;
        for body in &self.bodies {
            let mut encoded = Writer::new();
            encode_server_body(body, limits, &mut encoded)?;
            if encoded.len() + 1 > body_cap {
                return Err(PhysicsError::LimitExceeded {
                    field: "physics body",
                    limit: body_cap,
                });
            }
            if !current.is_empty() && current.len() + encoded.len() + 1 > body_cap {
                finish_server_packet(&mut current, last_omit, &mut packets);
                current = Writer::new();
            }
            current.bytes(encoded.as_slice());
            last_omit = body.omit_child_list;
        }
        finish_server_packet(&mut current, last_omit, &mut packets);
        Ok(packets)
    }
}

fn finish_server_packet(writer: &mut Writer, last_omit: bool, packets: &mut Vec<Vec<u8>>) {
    if writer.is_empty() {
        return;
    }
    if last_omit {
        writer.u8(0);
    }
    let mut message = Writer::with_capacity(1 + writer.len());
    message.u8(ID_PHYSICS).bytes(writer.as_slice());
    packets.push(message.into_inner());
    *writer = Writer::new();
}

fn encode_client_body(
    body: &ClientBody,
    limits: &PhysicsLimits,
    writer: &mut Writer,
) -> Result<(), PhysicsError> {
    check_body_referent(body.referent)?;
    body.referent.encode(writer);
    let flags =
        body.humanoid_state.ordinal() | FLAG_NO_CHILDREN | (body.unknown_flags & FLAG_UNKNOWN_MASK);
    writer.u8(flags);
    encode_motors(&body.motors, limits, writer)?;
    encode_frame(&body.frame, writer)?;
    Ok(())
}

fn decode_client_body(
    reader: &mut Reader<'_>,
    limits: &PhysicsLimits,
    referent: Referent,
) -> Result<ClientBody, PhysicsError> {
    // The referent was already consumed by the packet loop.
    let flags = reader.u8()?;
    let humanoid_state = HumanoidState::from_ordinal(flags);
    let unknown_flags = flags & FLAG_UNKNOWN_MASK;
    let motors = decode_motors(reader, limits)?;
    let frame = decode_frame(reader)?;
    Ok(ClientBody {
        referent,
        humanoid_state,
        motors,
        frame,
        unknown_flags,
    })
}

fn encode_server_body(
    body: &ServerBody,
    limits: &PhysicsLimits,
    writer: &mut Writer,
) -> Result<(), PhysicsError> {
    check_body_referent(body.referent)?;
    if body.omit_child_list && !body.children.is_empty() {
        return Err(PhysicsError::InvalidField(
            "server body omits a non-empty child list",
        ));
    }
    let max_history = limits.max_history.min(usize::from(u8::MAX));
    check_count(body.history.len(), max_history, "physics history")?;
    check_count(body.children.len(), limits.max_children, "physics children")?;
    let flags = body.humanoid_state.ordinal()
        | if body.omit_child_list {
            FLAG_NO_CHILDREN
        } else {
            0
        }
        | (body.unknown_flags & FLAG_UNKNOWN_MASK);
    body.referent.encode(writer);
    writer.u8(flags);
    encode_motors(&body.motors, limits, writer)?;
    writer.u8(body.history.len() as u8);
    for sample in &body.history {
        if !sample.interval.is_finite() {
            return Err(PhysicsError::NonFinite {
                field: "history interval",
            });
        }
        writer.u32_be(sample.interval.to_bits());
        encode_frame(&sample.frame, writer)?;
    }
    if !body.omit_child_list {
        for child in &body.children {
            check_body_referent(child.referent)?;
            child.referent.encode(writer);
            encode_motors(&child.motors, limits, writer)?;
            encode_frame(&child.frame, writer)?;
        }
        writer.u8(0);
    }
    Ok(())
}

fn decode_server_body(
    reader: &mut Reader<'_>,
    limits: &PhysicsLimits,
    referent: Referent,
) -> Result<ServerBody, PhysicsError> {
    let flags = reader.u8()?;
    let humanoid_state = HumanoidState::from_ordinal(flags);
    let unknown_flags = flags & FLAG_UNKNOWN_MASK;
    let omit_child_list = flags & FLAG_NO_CHILDREN != 0;
    let motors = decode_motors(reader, limits)?;
    let history_count = usize::from(reader.u8()?);
    if history_count > limits.max_history {
        return Err(PhysicsError::LimitExceeded {
            field: "physics history",
            limit: limits.max_history,
        });
    }
    let mut history = Vec::with_capacity(history_count);
    for _ in 0..history_count {
        let interval = f32::from_bits(reader.u32_be()?);
        if !interval.is_finite() {
            return Err(PhysicsError::NonFinite {
                field: "history interval",
            });
        }
        history.push(HistoryFrame::new(interval, decode_frame(reader)?));
    }
    let mut children = Vec::new();
    if !omit_child_list {
        loop {
            let child = Referent::decode(reader)?;
            if child.is_null() {
                break;
            }
            if children.len() >= limits.max_children {
                return Err(PhysicsError::LimitExceeded {
                    field: "physics children",
                    limit: limits.max_children,
                });
            }
            let motors = decode_motors(reader, limits)?;
            let frame = decode_frame(reader)?;
            children.push(ChildBody {
                referent: child,
                motors,
                frame,
            });
        }
    }
    Ok(ServerBody {
        referent,
        humanoid_state,
        motors,
        history,
        children,
        omit_child_list,
        unknown_flags,
    })
}

fn encode_motors(
    motors: &[Motor],
    limits: &PhysicsLimits,
    writer: &mut Writer,
) -> Result<(), PhysicsError> {
    check_count(motors.len(), limits.max_motors, "physics motors")?;
    writer.var_uint(motors.len() as u64);
    for motor in motors {
        quant::encode_motor(motor, writer)?;
    }
    Ok(())
}

fn decode_motors(
    reader: &mut Reader<'_>,
    limits: &PhysicsLimits,
) -> Result<Vec<Motor>, PhysicsError> {
    let count = reader
        .var_uint_usize(limits.max_motors)
        .map_err(|error| match error {
            rbx_raknet::error::Error::LimitExceeded { .. } => PhysicsError::LimitExceeded {
                field: "physics motors",
                limit: limits.max_motors,
            },
            other => PhysicsError::from(other),
        })?;
    let mut motors = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        motors.push(quant::decode_motor(reader)?);
    }
    Ok(motors)
}

fn encode_frame(frame: &PhysicsFrame, writer: &mut Writer) -> Result<(), PhysicsError> {
    quant::encode_position(frame.cframe.position(), writer)?;
    quant::encode_rotation(frame.cframe, writer)?;
    quant::encode_velocity(frame.linear_velocity, writer)?;
    quant::encode_velocity(frame.angular_velocity, writer)?;
    match frame.platform_child {
        Some(referent) => {
            check_body_referent(referent)?;
            writer.u8(1);
            referent.encode(writer);
        }
        None => {
            writer.u8(0);
        }
    }
    Ok(())
}

fn decode_frame(reader: &mut Reader<'_>) -> Result<PhysicsFrame, PhysicsError> {
    let position = quant::decode_position(reader)?;
    let rotation = quant::decode_rotation(reader)?;
    let rotation_components = rotation.get_components();
    let cframe = CFrame::from_components(
        position.x,
        position.y,
        position.z,
        rotation_components[3],
        rotation_components[4],
        rotation_components[5],
        rotation_components[6],
        rotation_components[7],
        rotation_components[8],
        rotation_components[9],
        rotation_components[10],
        rotation_components[11],
    );
    let linear_velocity = quant::decode_velocity(reader)?;
    let angular_velocity = quant::decode_velocity(reader)?;
    let has_platform_child = reader.u8()?;
    let platform_child = if has_platform_child != 0 {
        let referent = Referent::decode(reader)?;
        check_body_referent(referent)?;
        Some(referent)
    } else {
        None
    };
    Ok(PhysicsFrame {
        cframe,
        linear_velocity,
        angular_velocity,
        platform_child,
    })
}

fn check_body_referent(referent: Referent) -> Result<(), PhysicsError> {
    if referent.is_null() {
        Err(PhysicsError::NullReferent {
            field: "body referent",
        })
    } else {
        Ok(())
    }
}

fn check_count(value: usize, limit: usize, field: &'static str) -> Result<(), PhysicsError> {
    if value > limit {
        Err(PhysicsError::LimitExceeded { field, limit })
    } else {
        Ok(())
    }
}
