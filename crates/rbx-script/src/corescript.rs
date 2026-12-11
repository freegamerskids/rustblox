//! Core-script sources, the engine registry and `AddCoreScriptLocal`.
//!
//! Core scripts are `ModuleScript`s that the engine, not a place, starts. They
//! run with core identity, may reach `RobloxScriptSecurity` members, and are
//! resolved by a patch-relative name such as
//! `"CoreScripts/CoreScriptErrorReporter"` rather than by an instance
//! reference. [`ScriptContext::set_core_script_registry`] supplies the sources;
//! [`add_core_script_local`] is the loader behind the reflected
//! `ScriptContext:AddCoreScriptLocal` member.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{Lua, Value};
use rbx_dom::Instance;
use rbx_variant::ProtectedString;

use crate::error::ScriptError;
use crate::globals;
use crate::host::{self, HostState};

/// One engine-held core-script source.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CoreScriptSource {
    /// Luau source text.
    Text(String),
    /// A precompiled Luau chunk, as delivered in the Studio source package.
    Bytecode(Vec<u8>),
}

impl CoreScriptSource {
    /// Builds a text source.
    pub fn text(source: impl Into<String>) -> Self {
        Self::Text(source.into())
    }

    /// Builds a compiled source.
    pub fn bytecode(bytes: impl Into<Vec<u8>>) -> Self {
        Self::Bytecode(bytes.into())
    }

    /// Compiles the chunk, preferring bytecode when present.
    pub(crate) fn load<'lua>(&'lua self, lua: &'lua Lua) -> mlua::chunk::Chunk<'lua> {
        match self {
            Self::Text(source) => lua.load(source.as_str()),
            Self::Bytecode(bytes) => lua.load(bytes.as_slice()),
        }
    }
}

/// Starts a core-script module instance.
///
/// The instance must be a `ModuleScript` whose `Source` or registered bytecode
/// is present. The thread runs immediately until it yields or returns; the
/// result value is ignored because the engine starts core modules for their
/// side effects.
pub(crate) fn start_core_script(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    script: &Instance,
) -> Result<(), ScriptError> {
    let referent = script.referent();
    let source = host.borrow().source_for(script);
    let full_name = script.get_full_name();
    let environment = globals::chunk_environment(lua, host, script)?;
    let function = match source
        .load(lua)
        .set_name(&full_name)
        .set_environment(environment)
        .into_function()
    {
        Ok(function) => function,
        Err(error) => {
            host::report_compile_error(lua, host, referent, error.to_string());
            return Ok(());
        }
    };
    {
        let mut state = host.borrow_mut();
        state.core_scripts.insert(referent);
        state.script_core.insert(referent);
    }
    let thread = host::create_function_thread(
        lua,
        host,
        vec![Value::Function(function)],
        0,
        Some(referent),
        true,
        None,
        Vec::new(),
    )?;
    host.borrow_mut().script_runtime(referent).thread = Some(thread);
    host::resume_thread(lua, host, thread, mlua::MultiValue::new(), None)
}

/// Creates and starts a registry core script under `parent`.
pub(crate) fn add_core_script_local(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    name: &str,
    parent: &Instance,
) -> Result<Option<Instance>, ScriptError> {
    let source = host.borrow().core_script_sources.get(name).cloned();
    let Some(source) = source else {
        let mut state = host.borrow_mut();
        state.output.push(crate::OutputRecord {
            kind: crate::OutputKind::Warn,
            text: format!("Missing core script {name}, hidden false"),
        });
        return Ok(None);
    };
    let dom = Rc::clone(&host.borrow().dom);
    let script = dom.new_instance_with_parent("ModuleScript", Some(parent))?;
    let short_name = name.rsplit('/').next().unwrap_or(name);
    script.set_name(short_name)?;
    let text = match &source {
        CoreScriptSource::Text(source) => source.clone(),
        CoreScriptSource::Bytecode(_) => String::new(),
    };
    script.load_property(
        "Source",
        rbx_variant::Variant::ProtectedString(ProtectedString(text)),
    )?;
    script.load_property("Archivable", rbx_variant::Variant::Bool(false))?;
    if let CoreScriptSource::Bytecode(bytes) = &source {
        host.borrow_mut()
            .module_bytecode
            .insert(script.referent(), bytes.clone());
    }
    host.borrow_mut().core_scripts.insert(script.referent());
    host.borrow_mut().script_core.insert(script.referent());
    crate::host::flush(lua, host)?;
    start_core_script(lua, host, &script)?;
    Ok(Some(script))
}

/// Stores the registry on the context.
pub(crate) fn install_registry(
    host: &Rc<RefCell<HostState>>,
    sources: HashMap<String, CoreScriptSource>,
) {
    host.borrow_mut().core_script_sources = sources;
}
