//! Live launch coverage for `docs/spec/launcher.md`.
//!
//! Ignored by default: it needs network access and `RUSTBLOX_ROBLOSECURITY`
//! or `RUSTBLOX_ROBLOX_COOKIE` in the environment. It mints one synthetic
//! `roblox-player:` URI with a real one-time account ticket, removes the
//! cookie from the child environment and asserts that `player launch` redeems
//! the URI ticket and reaches the join handshake.
//!
//! This test leaves the client after one headless frame. It never prints the
//! ticket, the cookie or the redeemed session.

#![cfg(unix)]

use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use player::engine::auth::{self, LiveTicketProvider};

#[test]
#[ignore = "needs network and a credential"]
fn a_launch_uri_redeems_its_ticket_and_reaches_the_join_handshake() {
    let Ok(credential) = auth::load_credential(None) else {
        eprintln!("RUSTBLOX_ROBLOX_COOKIE is not set; skipping");
        return;
    };
    let place_id = std::env::var("RUSTBLOX_LIVE_PLACE_ID")
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(1818);
    let mut provider =
        LiveTicketProvider::new(auth::UreqTicketHttp::new(), auth::SystemTicketClock);
    let ticket = provider
        .account_ticket(&credential)
        .expect("account ticket");
    let ticket_text = String::from_utf8(ticket.as_bytes().to_vec()).expect("ticket utf8");
    let launch_time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let place_launcher = format!(
        "https://www.roblox.com/Game/PlaceLauncher.ashx?request=RequestGame\
         &browserTrackerId=0&placeId={place_id}&isPlayTogetherGame=false"
    );
    let uri = format!(
        "roblox-player:1+launchmode:play+gameinfo:{}+launchtime:{launch_time}\
         +placelauncherurl:{}+browsertrackerid:0+robloxLocale:en_us\
         +gameLocale:en_us+LaunchExp:InApp",
        encode(&ticket_text),
        encode(&place_launcher)
    );
    let output = Command::new(env!("CARGO_BIN_EXE_player"))
        .arg("launch")
        .arg(&uri)
        .args(["--headless", "--frames", "1", "--foreground"])
        .env_remove("RUSTBLOX_ROBLOX_COOKIE")
        .env_remove("RUSTBLOX_ROBLOSECURITY")
        .output()
        .expect("run player launch");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    // A full join needs a reachable UDP game server. A `HandshakeFailed`
    // after the command got this far proves the URI ticket was redeemed, the
    // place ticket was issued and the client reached the RakNet handshake;
    // the place refusal path never carries that error.
    let joined = stdout.contains("joined: place_id=");
    let handshake =
        stderr.contains("HandshakeFailed") || stderr.contains("the live connection closed");
    assert!(
        joined || handshake,
        "the launch did not reach the join handshake: stdout={stdout} stderr={stderr}"
    );
    assert!(
        !stderr.contains("could not redeem the launch ticket"),
        "the URI ticket was not redeemed: {stderr}"
    );
    assert!(
        !stderr.contains("place refused"),
        "the place ticket was refused: {stderr}"
    );
    assert!(
        !stdout.contains(&ticket_text),
        "the host output leaked the account ticket"
    );
    if joined {
        eprintln!("launch reached the joined state");
    } else {
        eprintln!("launch reached the RakNet handshake; the server did not answer");
    }
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}
