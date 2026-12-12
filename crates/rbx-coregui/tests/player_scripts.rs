//! The `PlayerScripts` project loader: synthetic fixtures only.
//!
//! The real package is never committed. These fixtures exercise the same file
//! conventions: comments and trailing commas, `$path` as a file or a
//! `[file, directory]` pair, explicit `$className`/`$properties`, and a
//! directory that folds `init.lua` into its module.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rbx_coregui::player_scripts::{self, PlayerScriptNode};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn fixture(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "rbx-playerscripts-{}-{}-{name}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("fixture root");
    root
}

fn write(root: &std::path::Path, name: &str, text: &str) {
    let path = root.join(name);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("fixture directory");
    }
    fs::write(path, text).expect("fixture file");
}

fn node<'a>(nodes: &'a [PlayerScriptNode], name: &str) -> &'a PlayerScriptNode {
    nodes
        .iter()
        .find(|node| node.name == name)
        .unwrap_or_else(|| panic!("{name} is in the tree"))
}

#[test]
fn loads_the_default_player_script_tree() {
    let root = fixture("tree");
    write(
        &root,
        "default.rbxp",
        r#"{
            // project comments are allowed
            "instanceHierarchy": {
                "tree": {
                    "StarterPlayerScripts": {
                        "$className": "Folder",
                        "PlayerModule": {
                            "$className": "ModuleScript",
                            "$path": "Modules/PlayerModule.lua",
                            "CameraModule": {
                                "$path": ["Modules/CameraModule.lua", "Modules/CameraModule"],
                            },
                            "ControlModule": {
                                "$className": "ModuleScript",
                                "$path": "Modules/ControlModule",
                            },
                        },
                        "Unused": {
                            "$path": "Modules/Missing.lua",
                        },
                    },
                },
            },
        }"#,
    );
    write(&root, "Modules/PlayerModule.lua", "return {}\n");
    write(&root, "Modules/CameraModule.lua", "return {}\n");
    write(&root, "Modules/CameraModule/BaseCamera.lua", "return {}\n");
    write(&root, "Modules/ControlModule/init.lua", "return {}\n");
    write(&root, "Modules/ControlModule/Keyboard.lua", "return {}\n");
    write(
        &root,
        "PlayerScriptsLoader.rbxp",
        r#"{"instanceHierarchy":{"tree":{"StarterPlayer":{"StarterPlayerScripts":{
            "PlayerScriptsLoader": {"$className":"LocalScript","$path":"Modules/Loader.lua"}}}}}}"#,
    );
    write(&root, "Modules/Loader.lua", "return\n");
    write(
        &root,
        "PlayerScriptsCommon.rbxp",
        r#"{"instanceHierarchy":{"tree":{"StarterPlayer":{"StarterPlayerScripts":{
            "RbxCharacterSounds": {"$className":"LocalScript","$path":"Modules/Sounds.lua",
                "AtomicBinding": {"$path":"Modules/AtomicBinding.lua"}}}}}}}"#,
    );
    write(&root, "Modules/Sounds.lua", "return\n");
    write(&root, "Modules/AtomicBinding.lua", "return {}\n");

    let source = player_scripts::load(&root).expect("load the project");
    assert_eq!(source.root(), root.as_path());
    assert!(
        source
            .warnings()
            .iter()
            .any(|warning| warning.contains("Missing.lua"))
    );
    let nodes = source.nodes();
    assert_eq!(nodes.len(), 3);

    let module = node(nodes, "PlayerModule");
    assert_eq!(module.class, "ModuleScript");
    assert!(module.payload.is_some());
    let camera = node(&module.children, "CameraModule");
    assert_eq!(camera.class, "ModuleScript");
    assert!(
        camera
            .children
            .iter()
            .any(|child| child.name == "BaseCamera")
    );
    let control = node(&module.children, "ControlModule");
    assert_eq!(control.class, "ModuleScript");
    assert!(
        control
            .children
            .iter()
            .any(|child| child.name == "Keyboard")
    );

    let loader = node(nodes, "PlayerScriptsLoader");
    assert_eq!(loader.class, "LocalScript");
    let sounds = node(nodes, "RbxCharacterSounds");
    assert_eq!(sounds.class, "LocalScript");
    assert!(
        sounds
            .children
            .iter()
            .any(|child| child.name == "AtomicBinding")
    );

    let dom = rbx_dom::Dom::with_reflection();
    let parent = dom.create_for_load("Folder").expect("parent");
    let installed = source.install(&dom, &parent).expect("install");
    assert_eq!(installed.len(), 3);
    let installed_module = parent
        .find_first_child("PlayerModule", false)
        .expect("PlayerModule instance");
    assert_eq!(installed_module.class_name(), "ModuleScript");
    let installed_loader = parent
        .find_first_child("PlayerScriptsLoader", false)
        .expect("loader instance");
    assert_eq!(installed_loader.class_name(), "LocalScript");
    assert_eq!(
        installed_loader.get_property("Disabled"),
        Some(rbx_variant::Variant::Bool(false))
    );
    assert!(
        installed_module
            .find_first_child("CameraModule", false)
            .is_some()
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn missing_default_project_is_an_error() {
    let root = fixture("empty");
    assert!(player_scripts::load(&root).is_err());
    let _ = fs::remove_dir_all(&root);
}
