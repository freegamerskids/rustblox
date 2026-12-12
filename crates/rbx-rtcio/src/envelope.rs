//! UDP envelope hook between the QUIC stack and the edge.
//!
//! Every datagram exchanged with the RbxTransport edge is RUPP-wrapped
//! (spec `docs/spec/quic-transport.md` §3). RUPP belongs to the edge protocol,
//! not to QUIC, so this crate keeps it out of the transport: the caller
//! supplies an [`EdgeEnvelope`] and every datagram send and receive passes
//! through it.

/// Wraps and unwraps the RUPP prefix around QUIC datagrams (spec §3).
///
/// Implementations must be cheap (they run on the QUIC I/O path) and
/// thread-safe. The canonical client prefix is 31 bytes:
///
/// ```text
/// 01 00 00 1f | 01 11 01 <16-byte TokenValue> | 02 06 <IPv4> <u16 BE port>
/// ```
///
/// A [`None`] from [`EdgeEnvelope::unwrap`] means "this datagram is bare
/// QUIC"; the transport accepts it defensively, as §3 requires.
pub trait EdgeEnvelope: Send + Sync + 'static {
    /// Write the wrapped form of `inner` (one QUIC datagram) into `out`.
    ///
    /// The transport clears `out` before calling this method; implementations
    /// should still replace its contents rather than append, so other callers
    /// can reuse a scratch buffer.
    fn wrap(&self, inner: &[u8], out: &mut Vec<u8>);

    /// Return the bare QUIC datagram contained in `datagram`, or [`None`] if
    /// the datagram is not enveloped.
    fn unwrap<'q>(&self, datagram: &'q [u8]) -> Option<&'q [u8]>;
}
