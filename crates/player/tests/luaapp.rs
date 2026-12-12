//! Real Roblox LuaApp boot test.
//!
//! The repository never carries Roblox code or assets. This test reads the
//! git-ignored `rbx-corescripts-cache` and is ignored by default; run it with
//! `cargo test -p player --test luaapp -- --ignored`.

use std::path::PathBuf;

use player::app::{App, AppOptions};

fn cache_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rbx-corescripts-cache")
}

#[test]
#[ignore = "needs Roblox UniversalApp content in rbx-corescripts-cache"]
fn the_lua_app_root_mounts_without_script_errors() {
    let root = cache_root();
    if !root.join("0.750.0.7502041").is_dir() {
        eprintln!("skipping: {} has no pinned client content", root.display());
        return;
    }
    let mut options = AppOptions::new();
    options.content_cache_dir = root;
    options.asset_cache_dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rbx-assets-cache");
    options.fetch_assets = false;
    let mut app = App::boot(&options).expect("the app DataModel boots");
    for _ in 0..180 {
        app.engine_mut().advance(1.0 / 60.0);
    }
    assert!(
        app.engine().errors().is_empty(),
        "uncaught app errors: {:?}",
        app.engine().errors()
    );
    let core = rbx_coregui::core_gui_root(&app.engine().context().dom())
        .expect("the app DataModel has CoreGui");
    assert_eq!(
        core.get_attribute("RustbloxAppLauncher"),
        Some(rbx_variant::Variant::String("launched".to_owned())),
        "the native app launcher ran"
    );
    assert!(
        core.descendants()
            .iter()
            .any(|node| node.name() == "LuaAppScreenGui"),
        "the LuaApp root mounted under CoreGui"
    );
}
