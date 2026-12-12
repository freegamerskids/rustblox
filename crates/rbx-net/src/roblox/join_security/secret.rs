//! Zeroizing wrappers for key material and other join secrets.
//!
//! Join security handles two kinds of sensitive bytes: keys derived from the
//! join script, and the ticket/hash material those keys are derived from.
//! Neither may appear in a log, a `Debug` rendering, an error message or an
//! allocator-reused buffer. [`SecretBytes`] owns a heap buffer and wipes it on
//! drop; it renders as a length only.
//!
//! Equality is constant time when both sides are [`SecretBytes`], so a
//! comparison against a peer-supplied value cannot leak how many leading
//! bytes matched.

use subtle::ConstantTimeEq as _;
use zeroize::{Zeroize, Zeroizing};

/// An owned byte string that is wiped on drop and never rendered.
///
/// The inner buffer is zeroized when the value is dropped and whenever the
/// value is overwritten. `Debug` prints only the byte count.
pub struct SecretBytes(Zeroizing<Vec<u8>>);

impl SecretBytes {
    /// Copies `bytes` into a new secret buffer.
    pub fn new(bytes: &[u8]) -> Self {
        Self(Zeroizing::new(bytes.to_vec()))
    }

    /// Creates a secret buffer from an already-owned vector.
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// The secret bytes.
    ///
    /// Callers must not log, format or persist the returned slice.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }

    /// The number of secret bytes.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// True when the secret is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Replaces the contents with `bytes`, wiping the old buffer first.
    pub fn replace(&mut self, bytes: &[u8]) {
        self.0.zeroize();
        self.0.clear();
        self.0.extend_from_slice(bytes);
    }

    /// Wipes the secret in place, leaving an empty buffer.
    pub fn clear(&mut self) {
        self.0.zeroize();
        self.0.clear();
    }

    /// Constant-time equality: the comparison time depends only on the
    /// lengths, not on where the buffers differ.
    ///
    /// Different lengths compare unequal without touching either buffer.
    pub fn ct_eq(&self, other: &Self) -> bool {
        if self.len() != other.len() {
            return false;
        }
        self.expose().ct_eq(other.expose()).into()
    }
}

impl Clone for SecretBytes {
    fn clone(&self) -> Self {
        Self::new(self.expose())
    }
}

impl std::fmt::Debug for SecretBytes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SecretBytes")
            .field("len", &self.len())
            .finish()
    }
}

impl From<Vec<u8>> for SecretBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self::from_vec(bytes)
    }
}

impl From<&[u8]> for SecretBytes {
    fn from(bytes: &[u8]) -> Self {
        Self::new(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_renders_the_bytes() {
        let secret = SecretBytes::new(&[0xde, 0xad, 0xbe, 0xef]);
        let rendered = format!("{secret:?}");
        assert!(rendered.contains("len: 4"), "{rendered}");
        assert!(!rendered.contains("222"), "{rendered}");
        assert!(!rendered.to_ascii_lowercase().contains("de"), "{rendered}");
    }

    #[test]
    fn equality_is_length_checked_then_constant_time() {
        let a = SecretBytes::new(&[1, 2, 3]);
        assert!(a.ct_eq(&SecretBytes::new(&[1, 2, 3])));
        assert!(!a.ct_eq(&SecretBytes::new(&[1, 2, 4])));
        assert!(!a.ct_eq(&SecretBytes::new(&[1, 2])));
        assert!(SecretBytes::new(&[]).ct_eq(&SecretBytes::new(&[])));
    }

    #[test]
    fn replace_and_clear_leave_an_empty_buffer() {
        let mut secret = SecretBytes::new(&[9; 32]);
        secret.replace(&[7; 16]);
        assert_eq!(secret.len(), 16);
        assert!(secret.expose().iter().all(|byte| *byte == 7));
        secret.clear();
        assert!(secret.is_empty());
    }
}
