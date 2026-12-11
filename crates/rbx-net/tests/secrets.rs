//! Secrets must never appear in `Debug` output and must be wiped on the drop paths.

use rbx_net::roblox::ClientConfig;

fn config_with_secrets() -> ClientConfig {
    ClientConfig {
        ticket: b"SECRET-TICKET-BYTES".to_vec(),
        security_key: b"SECRET-SECURITY-KEY".to_vec(),
        session_id: b"SECRET-SESSION-ID".to_vec(),
        ..ClientConfig::default()
    }
}

#[test]
fn client_config_debug_redacts_secrets() {
    let rendered = format!("{:?}", config_with_secrets());
    for secret in [
        "SECRET-TICKET-BYTES",
        "SECRET-SECURITY-KEY",
        "SECRET-SESSION-ID",
    ] {
        assert!(
            !rendered.contains(secret),
            "{secret} leaked into {rendered}"
        );
    }
    assert!(rendered.contains("<redacted"));
}

#[test]
fn zeroize_secrets_empties_the_buffers() {
    let mut config = config_with_secrets();
    config.zeroize_secrets();
    assert!(config.ticket.is_empty());
    assert!(config.security_key.is_empty());
    assert!(config.session_id.is_empty());
}
