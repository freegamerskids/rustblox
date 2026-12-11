//! The `ID_PHYSICS` (`0x85`) channel.
//!
//! `0x85` is the unreliable, high-frequency carrier for per-assembly
//! transforms, velocities, motors, humanoid state and child bodies
//! (`docs/spec/net-application-roblox.md` section 12.3). The client sends the
//! current state of assemblies it owns; the server broadcasts the other
//! assemblies with a short history and optional child bodies.
//!
//! # Pieces
//!
//! - [`PhysicsPacket`]/[`PhysicsMessage`]: the body and its optional `0x1B`
//!   timestamp wrapper.
//! - [`PhysicsSnapshot`]: the server's wire-shaped snapshot, split into
//!   messages at body boundaries.
//! - [`PhysicsReplica`]: client application into an [`rbx_dom::Dom`] replica
//!   and the no-echo upload path.
//! - [`NetworkStateTracker`]/[`NetworkStateUpdate`]: the
//!   `NetworkOwnerV3`/`NetworkIsSleeping` properties. The application spec
//!   puts them on the property channel, not on `0x85`; they are re-exported
//!   here because they describe the same assembly.
//!
//! # Ownership and humanoid state
//!
//! The client learns who simulates an assembly from `NetworkOwnerV3` and the
//! physics sender. Only the owner uploads; the server relays. The low five
//! bits of every entry carry the sender's `HumanoidStateType`; the client
//! applies them to the owning character's `Humanoid.NetworkHumanoidState` so a
//! remote character animates from authoritative state. The property is also
//! the reliable copy: a server should set it on every transition, and the
//! physics bits are the low-latency duplicate.
//!
//! # Confidence
//!
//! The field order, quantisation constants and flag bits 0-5 are documented.
//! Bits 6-7 are carried unchanged because the spec calls them unknown. The
//! timestamp-wrapper choice, the ambiguous child-list terminator and the
//! non-overlapping rotation/position masks are `[INFERENCE]` and isolated in
//! [`packet`] and [`quant`].

pub mod error;
pub mod packet;
pub mod quant;
pub mod replica;

#[cfg(test)]
mod tests;

pub use crate::roblox::visual::network::{NetworkStateTracker, NetworkStateUpdate};

/// Encodes `snapshot` once and broadcasts it to every joined server session.
///
/// Returns the number of messages sent per client. The caller owns the
/// session list; a session that is not joined returns its state error and
/// stops the broadcast.
///
/// # Errors
///
/// Returns the snapshot encoding error or the first session send error.
pub fn broadcast_physics(
    sessions: &mut [crate::roblox::ServerSession],
    now_ms: u64,
    snapshot: &PhysicsSnapshot,
    limits: &PhysicsLimits,
) -> Result<usize, crate::roblox::Error> {
    let packets = snapshot.encode_packets(limits)?;
    let mut sent = 0;
    for session in sessions {
        sent = session.send_physics_packets(now_ms, &packets)?;
    }
    Ok(sent)
}
pub use error::{PhysicsError, PhysicsLimits};
pub use packet::{
    ChildBody, ClientBody, FLAG_NO_CHILDREN, FLAG_UNKNOWN_MASK, HistoryFrame, HumanoidState,
    ID_PHYSICS, ID_TIMESTAMP, PhysicsDirection, PhysicsFrame, PhysicsMessage, PhysicsPacket,
    PhysicsSnapshot, PhysicsTimestamp, ServerBody,
};
pub use quant::{
    Motor, decode_motor, decode_position, decode_rotation, decode_velocity, encode_motor,
    encode_position, encode_rotation, encode_velocity, position_error_bound, velocity_error_bound,
};
pub use replica::{AppliedBody, AppliedMotion, PhysicsApplyReport, PhysicsReplica};
