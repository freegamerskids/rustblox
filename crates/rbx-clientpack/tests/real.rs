//! Local checks against the pinned client files.
//!
//! Run with `cargo test -p rbx-clientpack -- --ignored` after placing the
//! setup packages in the gitignored `rbx-corescripts-cache` directory.

use std::path::PathBuf;

use rbx_clientpack::{Format, Source};

fn cache() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../rbx-corescripts-cache/0.750.0.7502041")
}

#[test]
#[ignore = "needs Roblox CoreScripts"]
fn extracts_the_pinned_content_package() {
    let path = cache().join("dl/extracontent-models.zip");
    let bytes = std::fs::read(&path).expect("content package is in the cache");
    let extraction = rbx_clientpack::extract(&bytes).expect("archive parses");
    assert_eq!(extraction.format, Format::Zip);
    let names: Vec<&str> = extraction
        .packs
        .iter()
        .map(|pack| pack.name.as_str())
        .collect();
    assert!(names.contains(&"UniversalApp"), "packs: {names:?}");
    assert!(names.contains(&"InExperience"), "packs: {names:?}");

    let universal = extraction
        .packs
        .iter()
        .find(|pack| pack.name == "UniversalApp")
        .expect("UniversalApp");
    let stats = universal.stats();
    assert_eq!(stats.scripts, 4820);
    assert_eq!(stats.text_sources, 0);
    assert_eq!(stats.bytecode_sources, 4820);
    assert_eq!(stats.bytecode_versions.get(&14), Some(&4820));
    let starter = universal
        .entries
        .iter()
        .find(|entry| entry.path == "CoreScripts/LuaAppStarterScript")
        .expect("LuaApp starter");
    let Some(Source::Bytecode(bytecode)) = &starter.source else {
        panic!("compiled starter script");
    };
    assert_eq!(bytecode.version, 14);
    assert_eq!(bytecode.types_version, 3);
    assert_eq!(bytecode.trailer_len, 24);

    let in_experience = extraction
        .packs
        .iter()
        .find(|pack| pack.name == "InExperience")
        .expect("InExperience");
    assert_eq!(in_experience.stats().scripts, 41762);

    for pack in &extraction.packs {
        for entry in &pack.entries {
            if let Some(Source::Bytecode(bytecode)) = &entry.source {
                assert_eq!(bytecode.trailer_len, 24, "{}", entry.path);
                assert_eq!(bytecode.version, 14, "{}", entry.path);
                assert_eq!(bytecode.types_version, 3, "{}", entry.path);
            }
        }
    }
}

#[test]
#[ignore = "needs Roblox CoreScripts"]
fn desktop_clients_have_no_embedded_pack() {
    for name in ["RobloxPlayer", "dl/RobloxApp.zip"] {
        let path = if name == "RobloxPlayer" {
            cache().join("../../RobloxPlayer")
        } else {
            cache().join(name)
        };
        let bytes = std::fs::read(&path).expect("client file is present");
        let extraction = rbx_clientpack::extract(&bytes).expect("client parses");
        assert_eq!(extraction.version.as_deref(), Some("0.750.0.7502041"));
        assert!(
            extraction.packs.is_empty(),
            "desktop clients keep the pack in ExtraContent, not in the executable"
        );
    }
}
