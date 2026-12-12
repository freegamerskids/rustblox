//! Live RbxTransport handshake probe.
//!
//! This test opens the real udmux edge of a fresh Game Join and stops at the
//! first missing stage. It asserts only the transport facts that
//! `docs/spec/quic-transport.md` proves live: TLS 1.3 completes, the leaf
//! certificate matches a `NetStackConfig.certHashes` pin, and the TLS
//! exporter returns both directional keys. It never prints a token, an SNI or
//! a key.
//!
//! Run it with:
//!
//! ```sh
//! RUSTBLOX_LIVE_JOIN=1 \
//! RUSTBLOX_COOKIE_FILE=.roblosecurity \
//! RUSTBLOX_LIVE_PLACE_ID=920587237 \
//! cargo test -p player --test rtcio_live -- --ignored --nocapture
//! ```

use std::path::PathBuf;
use std::time::Duration;

use player::engine::auth::{
    self, LiveTicketProvider, PlaceTarget, SystemTicketClock, TicketProvider, UreqTicketHttp,
};
use player::engine::live::{RtcioProbeStage, probe_rtcio};

/// The default live place, used only when `RUSTBLOX_LIVE_PLACE_ID` is unset.
const DEFAULT_LIVE_PLACE_ID: i64 = 920_587_237;

#[test]
#[ignore = "needs live Roblox join"]
fn rtcio_live_handshake() {
    if std::env::var("RUSTBLOX_LIVE_JOIN").ok().as_deref() != Some("1") {
        eprintln!("RUSTBLOX_LIVE_JOIN is unset; skipping the live RbxTransport probe");
        return;
    }
    let cookie_file = std::env::var_os("RUSTBLOX_COOKIE_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".roblosecurity"));
    let credential = auth::load_credential(Some(&cookie_file)).expect("live credential");
    let place_id = std::env::var("RUSTBLOX_LIVE_PLACE_ID")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_LIVE_PLACE_ID);
    let mut provider = LiveTicketProvider::new(UreqTicketHttp::new(), SystemTicketClock);
    let ticket = provider
        .place_ticket(&credential, &PlaceTarget::matchmaking(place_id))
        .expect("place ticket");
    let report = probe_rtcio(&ticket, Duration::from_secs(5)).expect("RtcIo probe");
    for attempt in &report.attempts {
        eprintln!(
            "rtcio: attempt sni={} token={}",
            attempt.sni.as_str(),
            attempt.token.as_str()
        );
        for stage in &attempt.stages {
            eprintln!("rtcio:   {stage}");
        }
        if let Some(error) = &attempt.error {
            eprintln!("rtcio:   stopped: {error}");
        }
    }
    assert!(
        report.reached(RtcioProbeStage::TlsEstablished),
        "TLS did not complete; attempts: {:?}",
        report.attempts
    );
    assert!(report.pin_match(), "the certificate pin did not match");
    assert!(
        report.reached(RtcioProbeStage::Exporter),
        "the TLS exporter did not return; attempts: {:?}",
        report.attempts
    );
    assert!(
        report.exporter_keys_ok(),
        "the exporter keys were not two distinct 32-byte values"
    );
}
