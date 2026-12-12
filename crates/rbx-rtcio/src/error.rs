//! Errors returned by the RtcIo transport.

use std::fmt;

/// Anything that can go wrong while connecting or using an RtcIo transport.
#[derive(Debug)]
pub enum RtcioError {
    /// The configuration was rejected before any I/O happened.
    InvalidConfig(String),
    /// A local socket, thread or runtime operation failed.
    Io(std::io::Error),
    /// TLS configuration or handshake failure.
    Tls(String),
    /// The server certificate's SHA-256 DER hash is not in
    /// [`ClientConfig::cert_hashes`](crate::ClientConfig::cert_hashes).
    ///
    /// Spec §4.4: the leaf is self-signed, so there is no chain to fall back
    /// on; a certificate whose hash is not pinned is refused.
    CertificatePinMismatch {
        /// SHA-256 of the DER certificate the server presented.
        presented_sha256: [u8; 32],
    },
    /// QUIC connection setup failed before the TLS handshake completed.
    Handshake(String),
    /// The operation did not complete within the caller's timeout.
    Timeout,
    /// The QUIC connection is closed or the transport thread has stopped.
    ConnectionClosed(String),
    /// The peer does not accept QUIC DATAGRAM frames.
    DatagramsUnsupported,
    /// The datagram (payload plus its 7-byte channel header) exceeds the
    /// connection's maximum DATAGRAM size.
    DatagramTooLarge {
        /// Size of the datagram that was offered.
        len: usize,
        /// Largest datagram the connection accepts.
        max: usize,
    },
    /// The outbound reliable-channel queue is full; retry later.
    Backpressure,
    /// A reliable stream operation failed.
    Stream(String),
}

impl fmt::Display for RtcioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(f, "invalid RtcIo configuration: {message}"),
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::Tls(message) => write!(f, "TLS error: {message}"),
            Self::CertificatePinMismatch { presented_sha256 } => {
                write!(
                    f,
                    "server certificate pin mismatch: SHA-256 {} is not in cert_hashes",
                    hex(presented_sha256)
                )
            }
            Self::Handshake(message) => write!(f, "QUIC handshake failed: {message}"),
            Self::Timeout => f.write_str("operation timed out"),
            Self::ConnectionClosed(reason) => write!(f, "connection closed: {reason}"),
            Self::DatagramsUnsupported => {
                f.write_str("the peer does not support QUIC DATAGRAM frames")
            }
            Self::DatagramTooLarge { len, max } => {
                write!(f, "datagram of {len} bytes exceeds the {max}-byte limit")
            }
            Self::Backpressure => f.write_str("reliable-channel send queue is full"),
            Self::Stream(message) => write!(f, "reliable stream error: {message}"),
        }
    }
}

impl std::error::Error for RtcioError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for RtcioError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}
