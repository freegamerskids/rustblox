//! Session and instance identities used by the wire format.

use std::fmt;
use std::num::NonZeroU64;

/// A server-assigned network identity for an authoritative instance.
///
/// Net ids are non-zero, monotonically increasing and never reused while the
/// server lives. They are the only instance identity the protocol carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NetId(NonZeroU64);

impl NetId {
    /// Wraps a raw identifier; `None` for zero.
    pub const fn new(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(raw) => Some(Self(raw)),
            None => None,
        }
    }

    /// The raw identifier.
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for NetId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// A server-assigned identity for one connected client.
///
/// Client ids are non-zero and never reused while the server lives. They name
/// sessions, not players: a reconnect gets a fresh id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientId(u32);

impl ClientId {
    /// Wraps a raw identifier; `None` for zero.
    pub const fn new(raw: u32) -> Option<Self> {
        match std::num::NonZeroU32::new(raw) {
            Some(raw) => Some(Self(raw.get())),
            None => None,
        }
    }

    pub(crate) const fn allocate(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw identifier.
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for ClientId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// The identity of one outstanding remote-function call.
///
/// The invoker chooses the id; the responder echoes it in the result. Ids are
/// unique per invoker and direction while the call is outstanding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CallId(u64);

impl CallId {
    /// Wraps a raw identifier.
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw identifier.
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for CallId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_is_never_an_identity() {
        assert_eq!(NetId::new(0), None);
        assert_eq!(ClientId::new(0), None);
        assert_eq!(NetId::new(7).map(NetId::get), Some(7));
        assert_eq!(ClientId::new(9).map(ClientId::get), Some(9));
    }
}
