//! Join-derived parameters for dialing the RbxTransport edge.
//!
//! Field meanings follow `docs/spec/quic-transport.md` §2 (endpoint discovery),
//! §3 (RUPP envelope) and §4 (TLS). The values come from the Game Join
//! response; none of them are ever persisted by this crate.

use std::fmt;

/// Parameters needed to reach an RbxTransport edge.
///
/// Construct it with [`ClientConfig::new`] and fill the remaining fields from
/// the join script (spec §2.1):
///
/// - `edge_host`/`edge_port`: `UdmuxEndpoints[0].Address` and `NetStackPort`
///   (or `NetStackConfig.port`), never `MachineAddress` (spec §2.3);
/// - `token`/`token_version`: RUPP TLV1, the join's `TokenValue` with version
///   `0x01` (spec §3, §7.3);
/// - `machine_address`/`server_port`: inner RCC endpoint carried in RUPP TLV2
///   tag `0x02`, length 6 (spec §3);
/// - `sni`: the generated qdmux hostname (spec §2.3, §4.3);
/// - `cert_hashes`: the join's `NetStackConfig.certHashes`, SHA-256 of the DER
///   leaf certificate (spec §4.4);
/// - `alpn`: `rbx-rtcio` for the native transport (spec §4.2).
#[derive(Clone)]
pub struct ClientConfig {
    /// UDP host of the udmux edge, from `UdmuxEndpoints[0].Address`.
    pub edge_host: String,
    /// UDP port of the QUIC edge listener, from `NetStackPort`.
    pub edge_port: u16,
    /// RUPP TLV1 token: the join's `TokenValue` (spec §3, §7.3).
    pub token: [u8; 16],
    /// RUPP TLV1 token version; the join token uses `1` (spec §3).
    pub token_version: u8,
    /// Inner RCC IPv4 address carried in RUPP TLV2 (spec §3).
    pub machine_address: [u8; 4],
    /// Inner RCC port carried big-endian in RUPP TLV2 (spec §3).
    pub server_port: u16,
    /// TLS SNI: the qdmux hostname generated for this join (spec §2.3, §4.3).
    pub sni: String,
    /// Accepted SHA-256 hashes of the server's DER leaf certificate (spec §4.4).
    pub cert_hashes: Vec<[u8; 32]>,
    /// TLS ALPN list; the native RtcIo transport is `rbx-rtcio` (spec §4.2).
    pub alpn: Vec<u8>,
}

impl ClientConfig {
    /// Start a configuration for `edge_host:edge_port`.
    ///
    /// The ALPN defaults to the native `rbx-rtcio` label (spec §4.2); every
    /// other field starts empty and must be filled from the join response.
    pub fn new(edge_host: impl Into<String>, edge_port: u16) -> Self {
        Self {
            edge_host: edge_host.into(),
            edge_port,
            token: [0; 16],
            token_version: 1,
            machine_address: [0; 4],
            server_port: 0,
            sni: String::new(),
            cert_hashes: Vec::new(),
            alpn: b"rbx-rtcio".to_vec(),
        }
    }
}

impl fmt::Debug for ClientConfig {
    /// Prints the connection parameters with the RUPP token and the SNI
    /// redacted: the qdmux hostname's first label is a token in hex
    /// (spec §2.3), so it is treated as session material too.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientConfig")
            .field("edge_host", &self.edge_host)
            .field("edge_port", &self.edge_port)
            .field("token", &"<redacted>")
            .field("token_version", &self.token_version)
            .field("machine_address", &self.machine_address)
            .field("server_port", &self.server_port)
            .field("sni", &"<redacted>")
            .field("cert_hashes", &self.cert_hashes)
            .field("alpn", &self.alpn)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::ClientConfig;

    #[test]
    fn debug_redacts_session_material() {
        let mut config = ClientConfig::new("128.116.5.33", 59042);
        config.token = [0xde; 16];
        config.sni = "deadbeefdeadbeefdeadbeefdeadbeef-0a000001-c039.80.74.05.21.qdmux.roblox.com"
            .to_owned();
        let rendered = format!("{config:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains("222"));
        assert!(!rendered.contains("deadbeef"));
        assert!(rendered.contains("128.116.5.33"));
    }
}
