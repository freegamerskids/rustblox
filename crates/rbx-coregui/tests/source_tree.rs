//! Synthetic Studio-source tree mapping. No Roblox files are used.

use std::fs;
use std::path::{Path, PathBuf};

use rbx_coregui::CoreScriptOrigin;
use rbx_coregui::source::{ModuleSource, SourceNode};

fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("rbx-coregui-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("temp root");
    root
}

fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
    fs::write(path, contents).expect("file");
}

fn child<'a>(nodes: &'a [SourceNode], name: &str) -> &'a SourceNode {
    nodes
        .iter()
        .find(|node| node.name == name)
        .unwrap_or_else(|| panic!("missing node {name}"))
}

#[test]
fn maps_folders_init_files_and_packages() {
    let root = temp_root("source");
    write(&root, "CoreScripts/StarterScript.lua", "return true");
    write(
        &root,
        "CoreScripts/Modules/Common/init.lua",
        "return { Common = true }",
    );
    write(&root, "CoreScripts/Modules/Common/Child.lua", "return 1");
    write(
        &root,
        "CoreScripts/CoreScripts/ErrorReporter.lua",
        "return {}",
    );
    write(
        &root,
        "LuaPackages/Packages/Roact.lua",
        "return require(script._Index.Roact)",
    );
    write(
        &root,
        "LuaPackages/Packages/_Index/Roact/Roact/init.lua",
        "return { Roact = true }",
    );

    let loaded = rbx_coregui::source::load(&root, CoreScriptOrigin::Studio).expect("load");
    assert!(loaded.has_starter("StarterScript"));
    assert!(loaded.has_starter("CoreScripts/ErrorReporter"));
    assert_eq!(loaded.registry_len(), 2);

    let modules = child(loaded.gui(), "Modules");
    let common = child(&modules.children, "Common");
    assert!(matches!(
        common.source,
        Some(ModuleSource::Text(ref text)) if text.contains("Common = true")
    ));
    assert_eq!(child(&common.children, "Child").name, "Child");

    let packages = child(loaded.packages(), "Packages");
    let roact = child(&packages.children, "Roact");
    assert!(matches!(roact.source, Some(ModuleSource::Text(_))));
    let index = child(&packages.children, "_Index");
    let link = child(&index.children, "Roact");
    let implementation = child(&link.children, "Roact");
    assert!(matches!(
        implementation.source,
        Some(ModuleSource::Text(ref text)) if text.contains("Roact = true")
    ));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rejects_a_tree_without_starter() {
    let root = temp_root("nostarter");
    write(&root, "CoreScripts/CoreScripts/Other.lua", "return 1");
    assert!(rbx_coregui::source::load(&root, CoreScriptOrigin::Studio).is_err());
    let _ = fs::remove_dir_all(&root);
}

/// Builds a version-cache-shaped root: `<base>/<version>/source`.
fn cache_root(name: &str) -> (PathBuf, PathBuf) {
    let base = temp_root(name);
    let version = base.join("0.0.0");
    let root = version.join("source");
    fs::create_dir_all(root.join("CoreScripts")).expect("source root");
    write(&root, "CoreScripts/StarterScript.lua", "return true");
    (version, root)
}

#[test]
fn compiled_origin_requires_the_player_patch() {
    let (_, root) = cache_root("compiled-missing");
    let error = rbx_coregui::source::load(&root, CoreScriptOrigin::Compiled)
        .expect_err("compiled origin needs the patch");
    assert!(matches!(
        error,
        rbx_coregui::source::SourceError::MissingCompiled(_)
    ));
    let _ = fs::remove_dir_all(root.parent().expect("version").parent().expect("base"));
}

#[test]
fn studio_origin_ignores_a_broken_player_patch() {
    let (version, root) = cache_root("studio-broken");
    fs::create_dir_all(version.join("dl")).expect("dl");
    fs::write(version.join("dl/extracontent-models.zip"), b"not a zip").expect("zip");
    let loaded = rbx_coregui::source::load(&root, CoreScriptOrigin::Studio).expect("studio load");
    assert_eq!(loaded.compiled_modules(), 0);
    assert!(loaded.warnings().is_empty());

    let error = rbx_coregui::source::load(&root, CoreScriptOrigin::Compiled)
        .expect_err("compiled origin reads the patch");
    assert!(matches!(
        error,
        rbx_coregui::source::SourceError::Compiled(_)
    ));

    let loaded = rbx_coregui::source::load(&root, CoreScriptOrigin::Auto)
        .expect("auto falls back to the Studio supplements");
    assert_eq!(loaded.compiled_modules(), 0);
    assert_eq!(loaded.warnings().len(), 1);
    assert!(loaded.warnings()[0].contains("compiled InExperience patch"));
    let _ = fs::remove_dir_all(version.parent().expect("base"));
}

#[test]
fn auto_uses_the_pre_extracted_supplements_without_a_patch() {
    let (version, root) = cache_root("auto-supplements");
    write(
        &root,
        "CoreGui/RobloxGui/Modules/Extra.lua",
        "return { Extra = true }",
    );
    let loaded = rbx_coregui::source::load(&root, CoreScriptOrigin::Auto).expect("auto load");
    let modules = child(loaded.gui(), "Modules");
    let extra = child(&modules.children, "Extra");
    assert!(matches!(extra.source, Some(ModuleSource::Text(_))));
    assert_eq!(loaded.compiled_modules(), 0);
    let _ = fs::remove_dir_all(version.parent().expect("base"));
}

fn real_source_root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../rbx-corescripts-cache/0.750.0.7502041/source");
    root.is_dir().then_some(root)
}

#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn loads_the_compiled_patch_by_default() {
    let Some(root) = real_source_root() else {
        return;
    };
    let loaded =
        rbx_coregui::source::load(&root, CoreScriptOrigin::Auto).expect("auto load succeeds");
    assert!(
        loaded.compiled_modules() > 40_000,
        "expected the InExperience patch to supply the in-experience modules, got {}",
        loaded.compiled_modules()
    );
    assert!(
        loaded.warnings().is_empty(),
        "compiled modules failed verification: {:?}",
        loaded.warnings().iter().take(10).collect::<Vec<_>>()
    );
}

#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn studio_origin_does_not_open_the_compiled_patch() {
    let Some(root) = real_source_root() else {
        return;
    };
    let loaded =
        rbx_coregui::source::load(&root, CoreScriptOrigin::Studio).expect("studio load succeeds");
    assert_eq!(loaded.compiled_modules(), 0);
    assert!(loaded.warnings().is_empty());
}

#[test]
fn generated_locales_replace_the_studio_core_table() {
    let root = temp_root("locales");
    write(&root, "CoreScripts/StarterScript.lua", "return true");
    write(
        &root,
        "CoreScripts/Modules/Common/Locales/en-us.lua",
        "return { core = true }",
    );
    write(
        &root,
        "CoreGui/RobloxGui/Modules/Common/Locales/en-us.lua",
        "return { generated = true }",
    );
    write(
        &root,
        "CoreGui/RobloxGui/Modules/Common/Locales/de-de.lua",
        "return { generated_de = true }",
    );

    let loaded = rbx_coregui::source::load(&root, CoreScriptOrigin::Studio).expect("load");
    let modules = child(loaded.gui(), "Modules");
    let common = child(&modules.children, "Common");
    let locales = child(&common.children, "Locales");
    let english = child(&locales.children, "en-us");
    assert!(matches!(
        english.source,
        Some(ModuleSource::Text(ref text)) if text.contains("generated = true")
    ));
    assert!(locales.children.iter().any(|node| node.name == "de-de"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "needs Roblox CoreScripts in rbx-corescripts-cache"]
fn a_warm_core_load_reuses_the_translated_bytecode_cache() {
    let Some(root) = real_source_root() else {
        return;
    };
    let cache = temp_root("bytecode-cache");
    let first = rbx_coregui::source::load_with_cache(&root, CoreScriptOrigin::Auto, Some(&cache))
        .expect("cold load");
    let pack = cache.join(rbx_bytecode::CACHE_FILE_NAME);
    assert!(pack.is_file(), "cold load writes the translation pack");
    assert_eq!(first.warnings(), &[] as &[String]);
    let modified = fs::metadata(&pack)
        .expect("metadata")
        .modified()
        .expect("time");

    std::thread::sleep(std::time::Duration::from_millis(20));
    let second = rbx_coregui::source::load_with_cache(&root, CoreScriptOrigin::Auto, Some(&cache))
        .expect("warm load");
    assert_eq!(first.compiled_modules(), second.compiled_modules());
    assert_eq!(second.warnings(), &[] as &[String]);
    assert_eq!(
        modified,
        fs::metadata(&pack)
            .expect("metadata")
            .modified()
            .expect("time"),
        "a warm load must not rewrite the pack"
    );
    let _ = fs::remove_dir_all(&cache);
}
