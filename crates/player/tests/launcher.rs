//! Command-line and packaging coverage for `docs/spec/launcher.md`.
//!
//! The launch plans are parsed in the same binary the desktop entry runs; the
//! install script is exercised with a temporary HOME/XDG tree and a fake
//! `xdg-mime`, so the owner's real URI handlers are never read or changed.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

const PLAY_URI: &str = "roblox-player:1+launchmode:play+gameinfo:AbC%2Bd%2F%3D\
     +launchtime:1700000000000\
     +placelauncherurl:https%3A%2F%2Fwww.roblox.com%2FGame%2FPlaceLauncher.ashx\
     %3Frequest%3DRequestGame%26browserTrackerId%3D42%26placeId%3D1818\
     %26isPlayTogetherGame%3Dfalse\
     +browsertrackerid:42+robloxLocale:en_us+gameLocale:pt_br+channel:zCanary\
     +LaunchExp:InApp";

fn player() -> &'static str {
    env!("CARGO_BIN_EXE_player")
}

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "rustblox-launcher-{tag}-{}-{sequence}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("temp dir");
    path
}

#[test]
fn dry_run_prints_a_redacted_join_plan() {
    let output = Command::new(player())
        .args(["launch", PLAY_URI, "--dry-run"])
        .output()
        .expect("run player");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("utf8");
    for expected in [
        "launch: join",
        "request: matchmaking",
        "place_id: 1818",
        "browser_tracker_id: 42",
        "locale: en_us",
        "game_locale: pt_br",
        "channel: zCanary",
        "gameinfo: present",
        "support: ready",
    ] {
        assert!(
            stdout.contains(expected),
            "missing {expected:?} in {stdout}"
        );
    }
    assert!(!stdout.contains("AbC+d/="), "the plan leaked the ticket");
    assert!(!stdout.contains("job_id: 0000"), "the plan printed an id");
}

#[test]
fn dry_run_routes_navigation_to_the_app() {
    let output = Command::new(player())
        .args([
            "launch",
            "roblox://navigation/games?secret=value",
            "--dry-run",
        ])
        .output()
        .expect("run player");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf8");
    assert!(stdout.contains("launch: app"));
    assert!(stdout.contains("deep_link: roblox://navigation/games"));
    assert!(!stdout.contains("secret=value"));
}

#[test]
fn a_bad_uri_exits_nonzero_without_a_plan() {
    let output = Command::new(player())
        .args(["launch", "https://www.roblox.com", "--dry-run"])
        .output()
        .expect("run player");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8(output.stderr).expect("utf8");
    assert!(stderr.contains("neither roblox-player: nor roblox://"));
}

/// Writes a fake `xdg-mime` that records its arguments.
fn install_fakes(directory: &Path) -> PathBuf {
    let log = directory.join("handler.log");
    let fake = directory.join("fakebin");
    std::fs::create_dir_all(&fake).expect("fake bin");
    let script = format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n", log.display());
    for name in ["xdg-mime", "update-desktop-database"] {
        let path = fake.join(name);
        std::fs::write(&path, &script).expect("fake tool");
        let mut permissions = std::fs::metadata(&path).expect("meta").permissions();
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).expect("chmod");
    }
    log
}

#[test]
fn the_install_script_registers_both_schemes_in_a_sandbox() {
    let root = temp_dir("install");
    let log = install_fakes(&root);
    let home = root.join("home");
    let data = root.join("data");
    let bin = root.join("bin");
    std::fs::create_dir_all(&home).expect("home");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/linux/install.sh");
    let path = format!(
        "{}:{}",
        root.join("fakebin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let output = Command::new("bash")
        .arg(&script)
        .args(["--bin", player()])
        .env("HOME", &home)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_BIN_HOME", &bin)
        .env("PATH", path)
        .output()
        .expect("install");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let wrapper = bin.join("rustblox-player");
    let desktop = data.join("applications/rustblox-player.desktop");
    assert!(wrapper.is_file(), "missing wrapper");
    assert!(desktop.is_file(), "missing desktop entry");
    let entry = std::fs::read_to_string(&desktop).expect("desktop");
    assert!(entry.contains("MimeType=x-scheme-handler/roblox-player;x-scheme-handler/roblox;"));
    assert!(entry.contains("Exec=\""));
    assert!(entry.contains(" launch %u"));
    let wrapper_text = std::fs::read_to_string(&wrapper).expect("wrapper");
    assert!(wrapper_text.contains(" launch \"$@\""));
    let log_text = std::fs::read_to_string(&log).expect("handler log");
    assert!(log_text.contains("default rustblox-player.desktop x-scheme-handler/roblox-player"));
    assert!(log_text.contains("default rustblox-player.desktop x-scheme-handler/roblox"));
    // The wrapper itself routes through `player launch`.
    let help = Command::new(&wrapper)
        .arg("--help")
        .env("HOME", &home)
        .output()
        .expect("wrapper");
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("player launch"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_install_dry_run_changes_nothing() {
    let root = temp_dir("dry");
    let home = root.join("home");
    let data = root.join("data");
    let bin = root.join("bin");
    std::fs::create_dir_all(&home).expect("home");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/linux/install.sh");
    let output = Command::new("bash")
        .arg(&script)
        .args(["--bin", player(), "--dry-run"])
        .env("HOME", &home)
        .env("XDG_DATA_HOME", &data)
        .env("XDG_BIN_HOME", &bin)
        .output()
        .expect("dry run");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("utf8");
    assert!(stdout.contains(
        "register: xdg-mime default rustblox-player.desktop x-scheme-handler/roblox-player"
    ));
    assert!(!wrapper_exists(&bin), "the dry run created a wrapper");
    assert!(!data.exists(), "the dry run created a data directory");
    let _ = std::fs::remove_dir_all(&root);
}

fn wrapper_exists(bin: &Path) -> bool {
    bin.join("rustblox-player").exists()
}
