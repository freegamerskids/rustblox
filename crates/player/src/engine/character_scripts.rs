//! Default character scripts loaded from the official avatar content.
//!
//! The client's `content/avatar/scripts` directory holds the default
//! `Animate` LocalScript and the `Health` server script as ordinary models.
//! The engine inserts them into a player character when the place's
//! `StarterPlayer.StarterCharacterScripts` does not supply its own copy, the
//! same way the official client does. The models are never stored in this
//! repository; the caller supplies the extracted content root.
//!
//! The observable behaviour is `docs/spec/humanoid-character.md` sections
//! 3.10 and 3.14; `docs/spec/client-app.md` covers the player-script side.

use std::fs;
use std::path::Path;

use rbx_dom::{Dom, Instance};
use rbx_formats::Tree;

use super::EngineError;

/// The default character scripts read from one content root.
#[derive(Debug, Clone, Default)]
pub struct CharacterScriptsSource {
    /// The `Animate` LocalScript model for an R15 rig.
    pub r15_animate: Option<Tree>,
    /// The `Animate` LocalScript model for an R6 rig.
    pub r6_animate: Option<Tree>,
    /// The `Health` server-script model.
    pub health: Option<Tree>,
    /// `LocalScript` subtrees captured from the place's
    /// `StarterCharacterScripts` for client-side insertion.
    pub starter_local_scripts: Vec<Tree>,
    /// Whether a model was read but failed to parse.
    pub warnings: Vec<String>,
}

impl CharacterScriptsSource {
    /// Whether no default script was found.
    pub fn is_empty(&self) -> bool {
        self.r15_animate.is_none()
            && self.r6_animate.is_none()
            && self.health.is_none()
            && self.starter_local_scripts.is_empty()
    }

    /// Captures the place's `StarterCharacterScripts` `LocalScript`s for
    /// client-side insertion.
    ///
    /// The server-side clone carries `LocalScript`s in its tree, but a
    /// `LocalScript` does not replicate to a client. Every client inserts the
    /// captured subtrees into each player character.
    pub fn capture_starter_scripts(&mut self, dom: &Dom) {
        let Some(starter_player) = dom.root().find_service("StarterPlayer").ok().flatten() else {
            return;
        };
        let Some(container) = starter_player.find_first_child_of_class("StarterCharacterScripts")
        else {
            return;
        };
        self.starter_local_scripts.clear();
        for child in container.children() {
            if !child.is_a("LocalScript") {
                continue;
            }
            if let Ok(tree) = rbx_formats::dom::dom_to_tree(std::iter::once(&child)) {
                self.starter_local_scripts.push(tree);
            }
        }
    }
}

/// Reads every default character script below `root`.
///
/// `root` is the `content/avatar/scripts` directory of an installed client or
/// an extracted Studio content package. A missing directory yields `None`;
/// unreadable models are reported in [`CharacterScriptsSource::warnings`].
pub fn load(root: &Path) -> Option<CharacterScriptsSource> {
    let mut source = CharacterScriptsSource::default();
    let mut seen_root = false;
    for directory in [
        Some(root.to_path_buf()),
        root.parent().map(|parent| parent.join("unification")),
    ]
    .into_iter()
    .flatten()
    {
        if !directory.is_dir() {
            continue;
        }
        seen_root = true;
        read_directory(&directory, &mut source);
    }
    seen_root.then_some(source)
}

fn read_directory(root: &Path, source: &mut CharacterScriptsSource) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.ends_with(".rbxm") || name.ends_with(".rbxmx") || name.ends_with(".rbxms")) {
            continue;
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                source.warnings.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        let tree = match read_tree(&bytes) {
            Ok(tree) => tree,
            Err(error) => {
                source.warnings.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        let Some(root) = tree.roots.iter().find_map(|root| tree.items.get(root)) else {
            continue;
        };
        let root_name = root
            .properties
            .get("Name")
            .and_then(|value| match value {
                rbx_variant::Variant::String(name) => Some(name.as_str()),
                _ => None,
            })
            .unwrap_or("");
        if root.class == "LocalScript" && root_name == "Animate" {
            if name.contains("R6") {
                source.r6_animate.get_or_insert(tree);
            } else {
                source.r15_animate.get_or_insert(tree);
            }
        } else if root.class == "Script" && root_name == "Health" {
            source.health.get_or_insert(tree);
        }
    }
}

fn read_tree(bytes: &[u8]) -> Result<Tree, String> {
    if bytes.starts_with(b"<roblox xmlns") {
        rbx_formats::xml::XmlReader::new()
            .read(bytes)
            .map_err(|error| error.to_string())
    } else {
        rbx_formats::binary::read(bytes).map_err(|error| error.to_string())
    }
}

impl CharacterScriptsSource {
    /// Inserts the default `Animate` and `Health` scripts below `character`
    /// when the place did not supply them.
    ///
    /// `rig_type` is `Humanoid.RigType`: `1` is R15 and `0` is R6. The
    /// insertion is a deserialization, so the script's `Source` and its child
    /// `Animation` values come across unchanged. Returns the number of models
    /// inserted.
    pub(crate) fn install_defaults(
        &self,
        dom: &Dom,
        character: &Instance,
        rig_type: u32,
    ) -> Result<usize, EngineError> {
        let mut inserted = usize::from(self.install_animate(dom, character, rig_type).is_some());
        if let Some(tree) = &self.health
            && character.find_first_child("Health", false).is_none()
        {
            rbx_formats::dom::tree_to_dom(tree, dom, Some(character));
            inserted += 1;
        }
        Ok(inserted)
    }

    /// Inserts the place's captured `StarterCharacterScripts` `LocalScript`s.
    pub(crate) fn install_starter_local_scripts(
        &self,
        dom: &Dom,
        character: &Instance,
    ) -> Vec<Instance> {
        let mut copied = Vec::new();
        for tree in &self.starter_local_scripts {
            let Some(root) = tree.roots.first().and_then(|root| tree.items.get(root)) else {
                continue;
            };
            let name = root
                .properties
                .get("Name")
                .and_then(|value| match value {
                    rbx_variant::Variant::String(name) => Some(name.as_str()),
                    _ => None,
                })
                .unwrap_or("");
            if character.find_first_child(name, false).is_some() {
                continue;
            }
            rbx_formats::dom::tree_to_dom(tree, dom, Some(character));
            if let Some(instance) = character.find_first_child(name, false) {
                copied.push(instance);
            }
        }
        copied
    }

    /// Inserts the default `Animate` LocalScript below `character`.
    ///
    /// A `LocalScript` does not replicate from the server, so every client
    /// inserts its own copy into each player character. Returns whether a
    /// model was inserted.
    pub(crate) fn install_animate(
        &self,
        dom: &Dom,
        character: &Instance,
        rig_type: u32,
    ) -> Option<Instance> {
        let animate = if rig_type == 1 {
            self.r15_animate.as_ref().or(self.r6_animate.as_ref())
        } else {
            self.r6_animate.as_ref().or(self.r15_animate.as_ref())
        };
        let tree = animate?;
        if character.find_first_child("Animate", false).is_some() {
            return None;
        }
        rbx_formats::dom::tree_to_dom(tree, dom, Some(character));
        character.find_first_child("Animate", false)
    }
}

/// Copies `StarterPlayer.StarterCharacterScripts` into a detached character.
///
/// A place-supplied instance wins over the default model of the same name.
pub(crate) fn copy_starter_character_scripts(
    dom: &Dom,
    character: &Instance,
    starter_player: Option<&Instance>,
    local_only: bool,
) -> Result<usize, EngineError> {
    let Some(starter_player) = starter_player else {
        return Ok(0);
    };
    let Some(container) = starter_player.find_first_child_of_class("StarterCharacterScripts")
    else {
        return Ok(0);
    };
    let mut copied = 0;
    for child in container.children() {
        if local_only && !child.is_a("LocalScript") {
            continue;
        }
        if character.find_first_child(&child.name(), false).is_some() {
            continue;
        }
        let tree = rbx_formats::dom::dom_to_tree(std::iter::once(&child))
            .map_err(|error| EngineError::CharacterScripts(error.to_string()))?;
        rbx_formats::dom::tree_to_dom(&tree, dom, Some(character));
        copied += 1;
    }
    Ok(copied)
}
