//! Installation of the default `PlayerModule` script pair.
//!
//! `StarterPlayer.CreateDefaultPlayerModule` injects the default player
//! scripts at the player-scripts injection point. rustblox implements that with
//! two ordinary instances created from its own Luau sources:
//!
//! - `PlayerModule`, a `ModuleScript` exposing `GetControls`, `GetCameras`
//!   and `GetClickToMoveController`;
//! - `PlayerScriptsLoader`, a `LocalScript` that requires it and starts the
//!   default controllers.
//!
//! [`install_player_module_template`] injects the pair into the server's
//! `StarterPlayer.StarterPlayerScripts` before a session boots, so every client
//! receives it through the normal starter-script copy. A client whose
//! `PlayerScripts` already holds the pair disables the native controller, which
//! covers both the template path and a place that ships its own copy.
//!
//! [`install_client`] is the direct client-side path used by a live join: it
//! creates the pair in the local player's `PlayerScripts` before the script
//! host boots. It honours `StarterPlayer.CreateDefaultPlayerModule` when the
//! replica carries the service, and defaults to `true` when it does not.
//! Headless sessions never call either path, so they keep the native
//! controller.
//!
//! The observable contract is `docs/spec/client-app.md`.

use rbx_dom::{Dom, Instance};
use rbx_variant::{ProtectedString, Variant};

use rbx_corescripts::{
    PLAYER_MODULE_NAME, PLAYER_SCRIPTS_LOADER_NAME, player_module_source,
    player_scripts_loader_source,
};

use super::EngineError;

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

/// Injects the default `PlayerModule` pair into the server's starter-script
/// template.
///
/// This is the `StarterPlayer.CreateDefaultPlayerModule = true` injection
/// point. It runs before a session boots; clients receive the pair through the
/// normal `StarterPlayerScripts` copy into `Player.PlayerScripts`. A place that
/// already provides its own `PlayerModule` in the template is left alone.
///
/// Returns whether the pair was created. `false` means the property disabled
/// the injection or the place supplied its own module.
pub fn install_player_module_template(dom: &Dom) -> Result<bool, EngineError> {
    if !create_default_player_module(dom) {
        return Ok(false);
    }
    let starter = starter_player(dom)?;
    let container = script_container(dom, &starter, "StarterPlayerScripts")?;
    if container
        .find_first_child(PLAYER_MODULE_NAME, false)
        .is_some()
    {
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
    Ok(true)
}

/// Installs or finds the `PlayerModule` pair in a client's `PlayerScripts`.
///
/// `requested` is the host's opt-in: only the windowed play host sets it. The
/// path never replaces a place-supplied module. Returning `Some` means the
/// native controller must stay disabled; `None` means the native controller
/// owns the client.
pub(crate) fn install_client(
    dom: &Dom,
    local_player: Option<rbx_variant::Ref>,
    requested: bool,
) -> Result<Option<PlayerModuleInstall>, EngineError> {
    let Some(player) = local_player.and_then(|referent| dom.instance(referent)) else {
        return Ok(None);
    };
    let container = script_container(dom, &player, "PlayerScripts")?;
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
            let loader = create_script(
                dom,
                &container,
                "LocalScript",
                PLAYER_SCRIPTS_LOADER_NAME,
                player_scripts_loader_source(),
            )?;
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
    Ok(Some(PlayerModuleInstall {
        module,
        loader: Some(loader),
        created: true,
    }))
}
