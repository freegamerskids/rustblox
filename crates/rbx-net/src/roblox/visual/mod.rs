//! Specialised property channels that the ordinary join path excludes.
//!
//! `docs/spec/net-replication.md` section 3.6.1 says `BasePart.Position`,
//! `CFrame`, `Size`, `Color` and the physical assembly state reach clients
//! through transform, visual and physics channels even though the reflection
//! database tags several of them `NotReplicated`. The application spec
//! publishes the physics packet (`0x85`) but no dedicated visual packet.
//!
//! This module implements the visual and network-state half over the only
//! documented post-join property carrier, `ID_REPLIC_PROP` (`0x83/0x03`),
//! with a schema built by
//! [`JoinSchema::from_reflection_with_specialized`]. Creation records still
//! omit the properties, exactly as section 7.2 requires.
//!
//! # Property ownership
//!
//! | Property | Channel | Direction |
//! |:---------|:--------|:----------|
//! | `BasePart.Size`, `BasePart.Color`, `Part.Shape` | visual `0x03` | server to client |
//! | `BasePart.NetworkOwnerV3`, `BasePart.NetworkIsSleeping` | network state `0x03` | server to client |
//! | `BasePart.CFrame`, `AssemblyLinearVelocity`, `AssemblyAngularVelocity` | physics `0x85` | both |
//! | every other replicated property | ordinary `PROP` | server to client |
//!
//! Visual values are server-authoritative; there is no client upload. Physics
//! state is uploaded only by the assembly owner, through [`physics`].
//!
//! # Confidence
//!
//! The property tags, the `0x03` layout and the server-to-client direction are
//! documented. Using `0x03` as the visual carrier is `[INFERENCE]`: the
//! observable contract requires *some* specialised channel, the API tags prove
//! the ordinary path excludes the properties, and no public source names a
//! separate packet id.
//!
//! [`physics`]: crate::roblox::physics
//! [`JoinSchema::from_reflection_with_specialized`]: crate::roblox::join::JoinSchema::from_reflection_with_specialized

use rbx_variant::Ref;

use crate::roblox::messages::Referent;

pub mod channel;
pub mod error;
pub mod network;
mod prop;
pub mod replica;

pub use channel::{
    SPECIALIZED_PROPERTY_NAMES, VisualProperty, VisualQueue, VisualUpdate, schema_with_specialized,
};
pub use error::VisualError;
pub use network::{NetworkStateTracker, NetworkStateUpdate, network_state_schema};
pub use replica::VisualReplica;

/// Maps a wire referent into a local replica reference.
///
/// Referents in the local peer's namespace map to the instance id directly;
/// another peer's ids are packed into the high 32 bits so two namespaces
/// cannot collide. This is the same convention the join-data tree bridge
/// uses.
pub(crate) fn referent_to_ref(referent: Referent, local_peer: u32) -> Option<Ref> {
    if referent.is_null() {
        return None;
    }
    if referent.peer == local_peer {
        Ref::new(u64::from(referent.instance))
    } else {
        Ref::new((u64::from(referent.peer) << 32) | u64::from(referent.instance))
    }
}
