//! Plain effect identities.

/// A host-assigned id for one effect instance.
///
/// The simulation is dom-independent; the host maps instance trees onto these
/// ids. Writes to `Emit` and `Clear` are keyed by the same id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EffectId(u64);

impl EffectId {
    /// Builds an id from its raw value.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// The raw value.
    pub const fn get(self) -> u64 {
        self.0
    }
}
