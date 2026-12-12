//! Certificate pinning for the RbxTransport edge (spec §4.4).
//!
//! The edge presents a self-signed leaf with no SAN and no public chain.
//! Standard PKI verification cannot succeed, so the transport compares
//! SHA-256 over the DER leaf against the join's `NetStackConfig.certHashes`.
//! Hostname and revocation checks are deliberately not performed; every
//! certificate whose hash is not pinned is refused.

use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error, SignatureScheme};
use sha2::{Digest, Sha256};

/// Verifier that accepts only pinned SHA-256(DER) leaf certificates.
pub(crate) struct PinnedServerCertVerifier {
    pins: Vec<[u8; 32]>,
    provider: Arc<CryptoProvider>,
    rejection: Arc<Mutex<Option<[u8; 32]>>>,
}

impl PinnedServerCertVerifier {
    /// Create a verifier for `pins`, recording the first rejected hash in
    /// `rejection` so the connection error can name the pinned failure.
    pub(crate) fn new(
        pins: Vec<[u8; 32]>,
        provider: Arc<CryptoProvider>,
        rejection: Arc<Mutex<Option<[u8; 32]>>>,
    ) -> Self {
        Self {
            pins,
            provider,
            rejection,
        }
    }
}

impl std::fmt::Debug for PinnedServerCertVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinnedServerCertVerifier")
            .field("pins", &self.pins)
            .finish_non_exhaustive()
    }
}

impl ServerCertVerifier for PinnedServerCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let presented: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        if self.pins.iter().any(|pin| pin == &presented) {
            return Ok(ServerCertVerified::assertion());
        }
        if let Ok(mut slot) = self.rejection.lock() {
            *slot = Some(presented);
        }
        Err(Error::InvalidCertificate(rustls::CertificateError::Other(
            rustls::OtherError(Arc::new(PinMismatchError {
                presented_sha256: presented,
            })),
        )))
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Detailed reason carried inside rustls' generic certificate error.
#[derive(Debug)]
struct PinMismatchError {
    presented_sha256: [u8; 32],
}

impl std::fmt::Display for PinMismatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "server certificate SHA-256 pin mismatch (presented {})",
            hex(&self.presented_sha256)
        )
    }
}

impl std::error::Error for PinMismatchError {}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(text, "{byte:02x}");
    }
    text
}
