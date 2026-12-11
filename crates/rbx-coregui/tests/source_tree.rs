//! Synthetic Studio-source tree mapping. No Roblox files are used.

use std::fs;
use std::path::{Path, PathBuf};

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

    let loaded = rbx_coregui::source::load(&root).expect("load");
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
    assert!(rbx_coregui::source::load(&root).is_err());
    let _ = fs::remove_dir_all(&root);
}
