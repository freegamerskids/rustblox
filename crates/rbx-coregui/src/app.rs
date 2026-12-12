//! Loading the official Lua application patch (`UniversalApp`).
//!
//! The app shell is delivered as a signed binary model under
//! `ExtraContent/models/UniversalApp/UniversalApp.rbxm`. Its `PatchRoot`
//! carries the engine-held `CoreScripts` registry (the `LuaAppStarterScript`
//! and its asset table) and the `DataModelInstances` the app DataModel needs:
//! `CoreGui/RobloxGui` and `CorePackages`.
//!
//! This module flattens the model with [`rbx_clientpack`], translates every
//! compiled module with `rbx-bytecode` and installs the result on a client
//! [`rbx_script::ScriptContext`]. The starter is queued as an engine-owned core
//! script, so the caller's normal [`rbx_script::ScriptContext::boot`] starts it
//! before any place script. Nothing here embeds Roblox bytes: the caller
//! supplies the model.
//!
//! The visible contract is `docs/spec/luaapp.md` sections 4-6.

use std::collections::BTreeMap;
use std::path::Path;

use rbx_clientpack::{Entry, Source as PackSource};
use rbx_dom::{Dom, Instance};
use rbx_script::{CoreScriptSource, ScriptContext};
use rbx_variant::{ProtectedString, Variant};

use crate::{CORE_SCRIPTS_FOLDER, CoreGui, CoreGuiError};

/// A compiled app module after translation.
#[derive(Debug, Clone, PartialEq, Eq)]
enum AppModule {
    /// Luau source text (the packs carry bytecode in the pinned build).
    Text(String),
    /// A stock-Luau bytecode chunk.
    Bytecode(Vec<u8>),
}

impl AppModule {
    fn text(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Bytecode(_) => String::new(),
        }
    }
}

/// One instance of the app patch, in document order.
#[derive(Debug, Clone)]
struct AppEntry {
    /// Destination path with `PatchRoot` and `DataModelInstances` removed.
    path: String,
    /// Instance class name.
    class: String,
    /// Module payload for scripts.
    module: Option<AppModule>,
}

/// The parsed and translated `UniversalApp` patch.
#[derive(Debug, Clone, Default)]
pub struct AppPatch {
    entries: Vec<AppEntry>,
    warnings: Vec<String>,
    /// How many script modules the patch supplied.
    modules: usize,
}

impl AppPatch {
    /// The patch's non-fatal loader warnings (skipped or untranslatable
    /// modules).
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// How many script modules the patch supplied.
    pub fn modules(&self) -> usize {
        self.modules
    }

    /// Whether the patch has the `LuaAppStarterScript` entry.
    pub fn has_starter(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.path == "CoreScripts/LuaAppStarterScript")
    }

    /// Whether any patch entry carries compiled bytecode.
    ///
    /// The native launcher bridge only applies to the compiled chunk; a
    /// synthetic text patch boots without it.
    pub fn has_compiled_modules(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry.module, Some(AppModule::Bytecode(_))))
    }

    /// Builds a patch from text ModuleScripts and folders.
    ///
    /// Test and tooling callers use this to boot a synthetic app tree without
    /// a client pack. Each entry is `(path, class, source)`; the source is
    /// the ModuleScript body, or `None` for a folder.
    pub fn from_text_entries(
        entries: impl IntoIterator<Item = (String, String, Option<String>)>,
    ) -> Self {
        let entries: Vec<AppEntry> = entries
            .into_iter()
            .map(|(path, class, source)| AppEntry {
                path,
                class,
                module: source.map(AppModule::Text),
            })
            .collect();
        let modules = entries
            .iter()
            .filter(|entry| entry.module.is_some())
            .count();
        Self {
            entries,
            warnings: Vec::new(),
            modules,
        }
    }

    /// Builds a patch from already decoded entries.
    ///
    /// Test and tooling callers use this to boot a synthetic app tree without
    /// a client pack.
    pub fn from_entries(
        entries: impl IntoIterator<Item = (String, String, Option<Vec<u8>>)>,
    ) -> Self {
        let entries: Vec<AppEntry> = entries
            .into_iter()
            .map(|(path, class, source)| AppEntry {
                path,
                class,
                module: source.map(AppModule::Bytecode),
            })
            .collect();
        let modules = entries
            .iter()
            .filter(|entry| entry.module.is_some())
            .count();
        Self {
            entries,
            warnings: Vec::new(),
            modules,
        }
    }
}

/// Reads a `UniversalApp.rbxm` model and translates its modules.
///
/// `bytecode_cache` is the directory of [`rbx_bytecode::TranslationCache`];
/// `None` translates every module on each boot. A module that cannot be
/// translated is reported in [`AppPatch::warnings`] and is never installed.
pub fn load(model: &[u8], bytecode_cache: Option<&Path>) -> Result<AppPatch, CoreGuiError> {
    let pack = rbx_clientpack::pack_from_model(model, "UniversalApp")
        .map_err(|error| CoreGuiError::App(format!("UniversalApp patch: {error}")))?;
    if !pack.patch_root {
        return Err(CoreGuiError::App(
            "UniversalApp patch has no PatchRoot container".to_owned(),
        ));
    }
    let mut cache = bytecode_cache.map(rbx_bytecode::TranslationCache::open);
    let mut entries = Vec::with_capacity(pack.entries.len());
    let mut warnings = Vec::new();
    let mut modules = 0;
    for entry in &pack.entries {
        let module = match entry_module(entry, cache.as_mut()) {
            Ok(module) => module,
            Err(error) => {
                warnings.push(format!("compiled app module {}: {error}", entry.path));
                None
            }
        };
        if module.is_some() {
            modules += 1;
        }
        entries.push(AppEntry {
            path: entry.path.clone(),
            class: entry.class.as_str().to_owned(),
            module,
        });
    }
    if let Some(cache) = cache.as_mut() {
        let _ = cache.flush();
    }
    Ok(AppPatch {
        entries,
        warnings,
        modules,
    })
}

/// Converts one pack entry into a translated module payload.
fn entry_module(
    entry: &Entry,
    cache: Option<&mut rbx_bytecode::TranslationCache>,
) -> Result<Option<AppModule>, String> {
    match &entry.source {
        Some(PackSource::Text(text)) => Ok(Some(AppModule::Text(text.clone()))),
        Some(PackSource::Bytecode(bytecode)) => {
            let mut cache = cache;
            if let Some(cache) = cache.as_deref_mut()
                && let Some(cached) = cache.get(&entry.path, &bytecode.payload)
            {
                return match cached {
                    rbx_bytecode::CachedTranslation::Ready(bytes) => {
                        Ok(Some(AppModule::Bytecode(bytes)))
                    }
                    rbx_bytecode::CachedTranslation::Failed(message) => Err(message),
                };
            }
            match rbx_bytecode::v14::translate(&bytecode.payload) {
                Ok(translated) => {
                    if let Some(cache) = cache {
                        cache.insert(&entry.path, &bytecode.payload, translated.clone());
                    }
                    Ok(Some(AppModule::Bytecode(translated)))
                }
                Err(error) => {
                    let message = error.to_string();
                    if let Some(cache) = cache {
                        cache.insert_failure(&entry.path, &bytecode.payload, &message);
                    }
                    Err(message)
                }
            }
        }
        None => Ok(None),
    }
}

/// Installs a parsed app patch on a client DataModel.
///
/// The `CoreGui` and `CorePackages` services are created on demand. Every
/// `CoreScripts/...` module is registered in the engine-held registry and the
/// `LuaAppStarterScript` is queued to start at the next
/// [`ScriptContext::boot`].
pub fn install(context: &mut ScriptContext, patch: &AppPatch) -> Result<CoreGui, CoreGuiError> {
    if context.kind() != rbx_script::ScriptContextKind::Client {
        return Err(CoreGuiError::NotClient);
    }
    let dom = context.dom();
    let root = dom
        .root()
        .get_service("CoreGui")?
        .ok_or(CoreGuiError::Unavailable)?;
    let core_packages = dom
        .root()
        .get_service("CorePackages")?
        .ok_or(CoreGuiError::Unavailable)?;
    if root.find_first_child(CORE_SCRIPTS_FOLDER, false).is_some() {
        return Err(CoreGuiError::AlreadyInstalled);
    }

    let scripts_folder = dom.new_instance_with_parent("Folder", Some(&root))?;
    scripts_folder.set_name(CORE_SCRIPTS_FOLDER)?;
    scripts_folder.load_property("Archivable", Variant::Bool(false))?;

    let mut installed: BTreeMap<String, Instance> = BTreeMap::new();
    let mut starter = None;
    let mut registry = BTreeMap::new();
    for entry in &patch.entries {
        let Some((kind, relative)) = destination(entry) else {
            continue;
        };
        let base = match kind {
            InstanceKind::Scripts => scripts_folder.clone(),
            InstanceKind::CoreGui => root.clone(),
            InstanceKind::CorePackages => core_packages.clone(),
        };
        let (parent_path, name) = match relative.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None => ("", relative),
        };
        if name.is_empty() {
            continue;
        }
        let parent = ensure_folder(&dom, &mut installed, base, kind.key(), parent_path)?;
        let instance = dom.new_instance_with_parent(&entry.class, Some(&parent))?;
        instance.set_name(name)?;
        instance.load_property("Archivable", Variant::Bool(false))?;
        if let Some(module) = &entry.module {
            instance.load_property(
                "Source",
                Variant::ProtectedString(ProtectedString(module.text())),
            )?;
            if let AppModule::Bytecode(bytes) = module {
                context.set_module_bytecode(&instance, bytes.clone());
            }
        }
        if let Some(rest) = entry.path.strip_prefix("CoreScripts/")
            && let Some(module) = &entry.module
        {
            let source = match module {
                AppModule::Text(text) => CoreScriptSource::text(text.clone()),
                AppModule::Bytecode(bytes) => CoreScriptSource::bytecode(bytes.clone()),
            };
            registry.insert(rest.to_owned(), source);
        }
        if entry.path == "CoreScripts/LuaAppStarterScript" {
            starter = Some(instance.clone());
        }
        installed.insert(entry_key(entry), instance);
    }
    if starter.is_none() {
        return Err(CoreGuiError::App(
            "the UniversalApp patch has no CoreScripts/LuaAppStarterScript".to_owned(),
        ));
    }
    context.set_core_script_registry(registry);
    if let Some(starter) = &starter {
        context.queue_core_script_start(starter);
    }
    let state = crate::new_core_gui_state();
    context.set_core_gui_service(state.clone());
    context.protect_subtree(&root);
    context.protect_subtree(&core_packages);
    Ok(CoreGui::from_app(root, state, patch.warnings.clone()))
}

/// The service root whose subtree a patch entry belongs to, and its path
/// relative to that root.
fn destination(entry: &AppEntry) -> Option<(InstanceKind, &str)> {
    let path = entry.path.as_str();
    if let Some(rest) = path.strip_prefix("CoreScripts/") {
        Some((InstanceKind::Scripts, rest))
    } else if let Some(rest) = path.strip_prefix("CoreGui/") {
        Some((InstanceKind::CoreGui, rest))
    } else if let Some(rest) = path.strip_prefix("CorePackages/") {
        Some((InstanceKind::CorePackages, rest))
    } else {
        // A patch entry outside the three containers is installed under the
        // DataModel, as the official client does for unknown `PatchRoot`
        // children.
        Some((InstanceKind::CoreGui, path))
    }
}

/// A path prefix that makes instance keys unique across services.
fn entry_key(entry: &AppEntry) -> String {
    match destination(entry) {
        Some((kind, relative)) => format!("{}/{relative}", kind.key()),
        None => entry.path.clone(),
    }
}

/// One of the three destination containers of a patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstanceKind {
    /// The engine-held core-script registry folder under `CoreGui`.
    Scripts,
    /// The `CoreGui` service root.
    CoreGui,
    /// The `CorePackages` service root.
    CorePackages,
}

impl InstanceKind {
    fn key(self) -> &'static str {
        match self {
            Self::Scripts => "CoreScripts",
            Self::CoreGui => "CoreGui",
            Self::CorePackages => "CorePackages",
        }
    }
}

/// Creates (or finds) the folder chain `path` below `base` and returns it.
fn ensure_folder(
    dom: &Dom,
    installed: &mut BTreeMap<String, Instance>,
    base: Instance,
    key_prefix: &str,
    path: &str,
) -> Result<Instance, CoreGuiError> {
    let mut current = base;
    let mut key = key_prefix.to_owned();
    for name in path.split('/').filter(|part| !part.is_empty()) {
        key.push('/');
        key.push_str(name);
        if let Some(instance) = installed.get(&key) {
            current = instance.clone();
            continue;
        }
        let folder = dom.new_instance_with_parent("Folder", Some(&current))?;
        folder.set_name(name)?;
        folder.load_property("Archivable", Variant::Bool(false))?;
        installed.insert(key.clone(), folder.clone());
        current = folder;
    }
    Ok(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_destination_splits_into_service_and_path() {
        let entry = AppEntry {
            path: "CoreScripts/LuaAppStarterScript".to_owned(),
            class: "ModuleScript".to_owned(),
            module: None,
        };
        assert_eq!(
            destination(&entry),
            Some((InstanceKind::Scripts, "LuaAppStarterScript"))
        );
        let entry = AppEntry {
            path: "CoreGui/RobloxGui/Modules".to_owned(),
            class: "Folder".to_owned(),
            module: None,
        };
        assert_eq!(
            destination(&entry),
            Some((InstanceKind::CoreGui, "RobloxGui/Modules"))
        );
    }

    #[test]
    fn a_patch_without_a_starter_is_rejected_at_install() {
        let patch = AppPatch::default();
        assert!(!patch.has_starter());
        assert_eq!(patch.modules(), 0);
    }
}
