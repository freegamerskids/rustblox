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

#[test]
#[ignore = "needs Roblox CoreScripts"]
fn studio_source_coverage_against_the_in_experience_patch() {
    use std::collections::BTreeSet;

    use rbx_clientpack::{InstanceClass, ZipArchive, unpack_luapackages, unpack_scripts};

    let content = std::fs::read(cache().join("dl/extracontent-models.zip")).expect("models");
    let archive = ZipArchive::parse(&content).expect("archive");
    let entry = archive
        .entries()
        .iter()
        .find(|entry| entry.name().ends_with("InExperience.rbxm"))
        .expect("InExperience model");
    let model = archive.read(entry).expect("model bytes");
    let pack = rbx_clientpack::pack_from_model(&model, "InExperience").expect("pack");
    let patch: BTreeSet<String> = pack
        .entries
        .iter()
        .filter(|entry| entry.class == InstanceClass::ModuleScript)
        .map(|entry| entry.path.clone())
        .collect();

    let scripts = std::fs::read(cache().join("studio/extracontent-scripts.zip")).expect("scripts");
    let packages =
        std::fs::read(cache().join("studio/extracontent-luapackages.zip")).expect("luapackages");
    let mut source = BTreeSet::new();
    for tree in [
        unpack_scripts(&scripts).expect("scripts unpack"),
        unpack_luapackages(&packages).expect("packages unpack"),
    ] {
        for file in tree.files() {
            if let Some(path) = mapped_source(&file.path) {
                source.insert(path);
            }
        }
    }

    let matched = patch.intersection(&source).count();
    assert_eq!(patch.len(), 41_762);
    assert_eq!(source.len(), 6_854);
    assert_eq!(matched, 6_851);
    assert_eq!(
        source.difference(&patch).cloned().collect::<Vec<_>>(),
        [
            "CoreScripts/CEVStarterScript",
            "CoreScripts/Studio-StarterScript",
            "CoreScripts/StudioInterstitialAdStarterScript",
        ]
    );

    let group = |path: &str| {
        if path.starts_with("CoreGui/RobloxGui/Modules") {
            "coregui"
        } else if path.starts_with("CorePackages/Workspace/Packages") {
            "workspace"
        } else if path.starts_with("CorePackages/Packages") {
            "packages"
        } else if path.starts_with("CoreScripts") {
            "corescripts"
        } else {
            "other"
        }
    };
    let mut counts = std::collections::BTreeMap::new();
    for path in &patch {
        counts.entry(group(path)).or_insert((0usize, 0usize)).0 += 1;
    }
    for path in patch.intersection(&source) {
        counts.entry(group(path)).or_insert((0usize, 0usize)).1 += 1;
    }
    assert_eq!(counts.get("coregui"), Some(&(2_066, 1_985)));
    assert_eq!(counts.get("packages"), Some(&(4_796, 4_785)));
    assert_eq!(counts.get("workspace"), Some(&(34_817, 0)));
    assert_eq!(counts.get("corescripts"), Some(&(83, 81)));
}

fn mapped_source(path: &str) -> Option<String> {
    let instance = source_instance_path(path)?;
    if instance.starts_with("PlayerScripts/") {
        return None;
    }
    if let Some(rest) = instance.strip_prefix("CoreScripts/Modules/") {
        return Some(format!("CoreGui/RobloxGui/Modules/{rest}"));
    }
    if let Some(rest) = instance.strip_prefix("LuaPackages/") {
        return Some(format!("CorePackages/{rest}"));
    }
    Some(instance)
}

fn source_instance_path(path: &str) -> Option<String> {
    if path.ends_with(".test.lua")
        || path.ends_with(".test.luau")
        || path.ends_with(".story.lua")
        || path.ends_with(".story.luau")
        || path.ends_with(".snap.lua")
        || path.ends_with(".snap.luau")
    {
        return None;
    }
    let (parent, file) = match path.rsplit_once('/') {
        Some((parent, file)) => (format!("{parent}/"), file),
        None => (String::new(), path),
    };
    if file == "init.lua" || file == "init.luau" {
        return Some(parent.trim_end_matches('/').to_owned());
    }
    let stem = file
        .strip_suffix(".module.lua")
        .or_else(|| file.strip_suffix(".module.luau"))
        .or_else(|| file.strip_suffix(".server.lua"))
        .or_else(|| file.strip_suffix(".server.luau"))
        .or_else(|| file.strip_suffix(".client.lua"))
        .or_else(|| file.strip_suffix(".client.luau"))
        .or_else(|| file.strip_suffix(".lua"))
        .or_else(|| file.strip_suffix(".luau"))?;
    Some(format!("{parent}{stem}"))
}
