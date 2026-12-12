//! Installation of the default player and character scripts.
//!
//! `StarterPlayer.CreateDefaultPlayerModule` injects the default player
//! scripts at the player-scripts injection point. Two sources are supported:
//!
//! - Roblox's own `PlayerScripts` source package, mapped by
//!   [`rbx_coregui::player_scripts`] from the Studio build's `*.rbxp` project
//!   files. The host selects it with `--playerscripts roblox` or `auto`;
//! - rustblox's original Luau sources in `rbx-corescripts`, used when no
//!   Roblox source is available or `--playerscripts rustblox` is selected.
//!
//! [`install_player_scripts_template`] injects the tree into the server's
//! `StarterPlayer.StarterPlayerScripts` before a session boots, so every client
//! receives it through the normal starter-script copy. A client whose
//! `PlayerScripts` already holds a `PlayerModule` disables the native
//! controller, which covers both the template path and a place that ships its
//! own copy.
//!
//! [`install_client`] is the direct client-side path used by a live join: it
//! creates the scripts in the local player's `PlayerScripts` before the script
//! host boots. It honours `StarterPlayer.CreateDefaultPlayerModule` when the
//! replica carries the service, and defaults to `true` when it does not.
//!
//! The observable contract is `docs/spec/client-app.md`.

use rbx_coregui::player_scripts::{self, PlayerScriptsSource};
use rbx_dom::{Dom, Instance};
use rbx_variant::{ProtectedString, Variant};

use rbx_corescripts::{
    PLAYER_MODULE_NAME, PLAYER_SCRIPTS_LOADER_NAME, player_module_source,
    player_scripts_loader_source,
};

use super::EngineError;

/// The name of the default character sound LocalScript.
pub const CHARACTER_SOUNDS_NAME: &str = "RbxCharacterSounds";

/// The instances the client boot installed or found.
#[derive(Debug, Clone)]
pub(crate) struct PlayerModuleInstall {
    /// The `PlayerModule` ModuleScript.
    pub(crate) module: Instance,
    /// The `PlayerScriptsLoader` LocalScript.
    pub(crate) loader: Option<Instance>,
    /// Whether this installation created the scripts.
    pub(crate) created: bool,
}

/// The property that controls the default player-script injection.
const CREATE_DEFAULT_PLAYER_MODULE: &str = "CreateDefaultPlayerModule";

/// Reads `StarterPlayer.CreateDefaultPlayerModule` from a tree.
///
/// A tree without `StarterPlayer` uses the documented default `true`.
fn create_default_player_module(dom: &Dom) -> bool {
    let Some(starter_player) = dom.root().find_service("StarterPlayer").ok().flatten() else {
        return true;
    };
    match starter_player.get_property(CREATE_DEFAULT_PLAYER_MODULE) {
        Some(Variant::Bool(value)) => value,
        _ => true,
    }
}

/// The `StarterPlayer` service, created when the tree does not have one.
fn starter_player(dom: &Dom) -> Result<Instance, EngineError> {
    match dom.root().find_service("StarterPlayer")? {
        Some(service) => Ok(service),
        None => dom
            .root()
            .get_service("StarterPlayer")?
            .ok_or_else(|| EngineError::PlayerModule("StarterPlayer is unavailable".to_owned())),
    }
}

/// The `StarterPlayerScripts` or `PlayerScripts` container under `parent`.
fn script_container(dom: &Dom, parent: &Instance, class: &str) -> Result<Instance, EngineError> {
    if let Some(existing) = parent.find_first_child_of_class(class) {
        return Ok(existing);
    }
    let container = dom.new_instance_with_parent(class, Some(parent))?;
    Ok(container)
}

/// Finds a named child of exactly `class`.
fn find_script(parent: &Instance, name: &str, class: &str) -> Option<Instance> {
    parent
        .children()
        .into_iter()
        .find(|child| child.name() == name && child.is_a(class))
}

/// Creates one script instance with its embedded source.
fn create_script(
    dom: &Dom,
    parent: &Instance,
    class: &str,
    name: &str,
    source: &str,
) -> Result<Instance, EngineError> {
    let script = dom.new_instance_with_parent(class, Some(parent))?;
    script.set_name(name)?;
    script.load_property(
        "Source",
        Variant::ProtectedString(ProtectedString(source.to_owned())),
    )?;
    if class == "LocalScript" {
        script.load_property("Disabled", Variant::Bool(false))?;
    }
    Ok(script)
}

/// Installs one named node from a Roblox source tree, when it is present.
fn install_source_node(
    dom: &Dom,
    container: &Instance,
    source: &PlayerScriptsSource,
    name: &str,
) -> Result<Option<Instance>, EngineError> {
    let Some(node) = source.nodes().iter().find(|node| node.name == name) else {
        return Ok(None);
    };
    let installed = player_scripts::install_nodes(dom, container, std::slice::from_ref(node))
        .map_err(|error| EngineError::PlayerModule(error.to_string()))?;
    Ok(installed.into_iter().next())
}

/// Installs the source nodes whose names are not excluded.
fn install_source_except(
    dom: &Dom,
    container: &Instance,
    source: &PlayerScriptsSource,
    excluded: &[&str],
) -> Result<usize, EngineError> {
    let mut count = 0;
    for node in source.nodes() {
        if excluded.contains(&node.name.as_str())
            || container
                .children()
                .iter()
                .any(|child| child.name() == node.name)
        {
            continue;
        }
        player_scripts::install_nodes(dom, container, std::slice::from_ref(node))
            .map_err(|error| EngineError::PlayerModule(error.to_string()))?;
        count += 1;
    }
    Ok(count)
}

/// Whether `container` already holds every default player script.
fn has_player_module(container: &Instance) -> bool {
    find_script(container, PLAYER_MODULE_NAME, "ModuleScript").is_some()
}

/// Injects the default player scripts into the server's starter-script
/// template.
///
/// With a Roblox source tree this creates the shipped `PlayerModule`,
/// `PlayerScriptsLoader` and `RbxCharacterSounds` instances, leaving a
/// place-supplied instance of the same name alone. Without a source it creates
/// the original rustblox pair, preserving the historical template path.
///
/// Returns whether any instance was created. A place that already provides its
/// own `PlayerModule` is left alone (except for the default sounds).
pub fn install_player_scripts_template(
    dom: &Dom,
    source: Option<&PlayerScriptsSource>,
) -> Result<bool, EngineError> {
    let create_module = create_default_player_module(dom);
    let starter = starter_player(dom)?;
    let container = script_container(dom, &starter, "StarterPlayerScripts")?;
    let Some(source) = source else {
        if !create_module || has_player_module(&container) {
            return Ok(false);
        }
        create_script(
            dom,
            &container,
            "ModuleScript",
            PLAYER_MODULE_NAME,
            player_module_source(),
        )?;
        create_script(
            dom,
            &container,
            "LocalScript",
            PLAYER_SCRIPTS_LOADER_NAME,
            player_scripts_loader_source(),
        )?;
        return Ok(true);
    };
    let mut created = 0;
    if create_module && !has_player_module(&container) {
        if install_source_node(dom, &container, source, PLAYER_MODULE_NAME)?.is_some() {
            created += 1;
        }
        install_source_node(dom, &container, source, PLAYER_SCRIPTS_LOADER_NAME)?;
    }
    // The character sound script is a normal default player script; the
    // module property does not govern it. A place-supplied script wins.
    created += install_source_except(
        dom,
        &container,
        source,
        &[PLAYER_MODULE_NAME, PLAYER_SCRIPTS_LOADER_NAME],
    )?;
    Ok(created > 0)
}

/// The historical entry point: injects the rustblox `PlayerModule` pair.
pub fn install_player_module_template(dom: &Dom) -> Result<bool, EngineError> {
    install_player_scripts_template(dom, None)
}

/// Installs or finds the player scripts in a client's `PlayerScripts`.
///
/// `requested` is the host's opt-in for the scripted module: the windowed play
/// host and a live join set it. The path never replaces a place-supplied
/// module. Returning `Some` means the native controller must stay disabled;
/// `None` means the native controller owns the client.
pub(crate) fn install_client(
    dom: &Dom,
    local_player: Option<rbx_variant::Ref>,
    requested: bool,
    source: Option<&PlayerScriptsSource>,
) -> Result<Option<PlayerModuleInstall>, EngineError> {
    let Some(player) = local_player.and_then(|referent| dom.instance(referent)) else {
        return Ok(None);
    };
    let container = script_container(dom, &player, "PlayerScripts")?;
    if let Some(source) = source {
        // The default character sound script is independent of the
        // `CreateDefaultPlayerModule` property.
        install_source_except(
            dom,
            &container,
            source,
            &[PLAYER_MODULE_NAME, PLAYER_SCRIPTS_LOADER_NAME],
        )?;
    }
    let existing_module = find_script(&container, PLAYER_MODULE_NAME, "ModuleScript");
    if let Some(module) = existing_module {
        let loader = find_script(&container, PLAYER_SCRIPTS_LOADER_NAME, "LocalScript");
        if let Some(loader) = loader {
            return Ok(Some(PlayerModuleInstall {
                module,
                loader: Some(loader),
                created: false,
            }));
        }
        if requested {
            let loader = match source {
                Some(source) => {
                    install_source_node(dom, &container, source, PLAYER_SCRIPTS_LOADER_NAME)?
                }
                None => None,
            };
            let loader = match loader {
                Some(loader) => loader,
                None => create_script(
                    dom,
                    &container,
                    "LocalScript",
                    PLAYER_SCRIPTS_LOADER_NAME,
                    player_scripts_loader_source(),
                )?,
            };
            return Ok(Some(PlayerModuleInstall {
                module,
                loader: Some(loader),
                created: false,
            }));
        }
        // A place-supplied module without its loader is not started by us.
        return Ok(None);
    }
    if !requested || !create_default_player_module(dom) {
        return Ok(None);
    }
    let (module, loader) = match source {
        Some(source) => {
            let Some(module) = install_source_node(dom, &container, source, PLAYER_MODULE_NAME)?
            else {
                return Ok(None);
            };
            let Some(loader) =
                install_source_node(dom, &container, source, PLAYER_SCRIPTS_LOADER_NAME)?
            else {
                return Ok(None);
            };
            (module, loader)
        }
        None => {
            let module = create_script(
                dom,
                &container,
                "ModuleScript",
                PLAYER_MODULE_NAME,
                player_module_source(),
            )?;
            let loader = create_script(
                dom,
                &container,
                "LocalScript",
                PLAYER_SCRIPTS_LOADER_NAME,
                player_scripts_loader_source(),
            )?;
            (module, loader)
        }
    };
    Ok(Some(PlayerModuleInstall {
        module,
        loader: Some(loader),
        created: true,
    }))
}

/// The top-level default-player-script names the client treats as core
/// scripts.
pub fn core_player_script_names() -> [&'static str; 3] {
    [
        PLAYER_MODULE_NAME,
        PLAYER_SCRIPTS_LOADER_NAME,
        CHARACTER_SOUNDS_NAME,
    ]
}

/// Finds the installed default player scripts that must run with core-script
/// privilege.
pub(crate) fn core_scripts(container: &Instance) -> Vec<Instance> {
    core_player_script_names()
        .into_iter()
        .filter_map(|name| container.find_first_child(name, false))
        .collect()
}
