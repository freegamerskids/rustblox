//! The native LuaApp launcher bridge.
//!
//! The official client starts the app starter and then calls the bundled
//! launcher entry from its app controller. The entry is a function inside the
//! `bundled` chunk: it takes a request bridge, returns the launch callable,
//! and the launch callable takes the app's Rodux store. Without this call the
//! app mounts its React root but its authentication controller never runs.
//!
//! The names and the two-argument shape are observed in the pinned
//! `0.750.0.7502041` chunk (see `docs/spec/luaapp.md` section 13). The bridge
//! is a core script because it needs the engine's core-script capabilities and
//! must run after the app root has mounted.

use rbx_assets::ClientVersion;
use rbx_variant::{ProtectedString, Variant};

use crate::engine::{Engine, EngineError};

/// The pinned client this launcher contract was observed on.
const PINNED_VERSION: &str = rbx_assets::PINNED_CLIENT_VERSION;

/// The core script that invokes the launcher.
const LAUNCHER_SCRIPT: &str = r#"
-- rustblox: start the LuaApp authentication controller the way the native
-- client does. The app root mounts first; the launcher must not run while the
-- root is still building its own React tree.
local function warn_line(message)
    warn("rustblox app launcher: " .. tostring(message))
end

local CoreGui = game:GetService("CoreGui")
pcall(function() CoreGui:SetAttribute("RustbloxAppLauncher", "starting") end)
local deadline = os.clock() + 2
while os.clock() < deadline do
    if CoreGui:FindFirstChild("LuaAppScreenGui") then
        break
    end
    task.wait(0.05)
end
task.wait(0.1)

local CorePackages = game:GetService("CorePackages")
local chunks = CorePackages:FindFirstChild("LuauForgeChunks")
local bundle = chunks and chunks:FindFirstChild("bundled")
if not bundle then
    warn_line("CorePackages.LuauForgeChunks.bundled is missing")
    return
end

local ok_require, loaded = pcall(function()
    return require(bundle)
end)
if not ok_require or type(loaded) ~= "table" or type(loaded.mount) ~= "function" then
    warn_line("the bundled chunk has no mount entry: " .. tostring(loaded))
    return
end

local ok_container, container = pcall(loaded.mount, {})
if not ok_container or type(container) ~= "table" or type(container.loadModule) ~= "function" then
    warn_line("the bundled chunk has no module loader: " .. tostring(container))
    return
end

local ok_factory, launch_factory = pcall(container.loadModule, "guq")
if not ok_factory or type(launch_factory) ~= "function" then
    warn_line("the launcher module is missing: " .. tostring(launch_factory))
    return
end

local ok_store_module, store_module = pcall(container.loadModule, "dJo")
if not ok_store_module or type(store_module) ~= "table" or type(store_module.createStore) ~= "function" then
    warn_line("the app store module is missing: " .. tostring(store_module))
    return
end

local ok_store, store = pcall(store_module.createStore)
if not ok_store or type(store) ~= "table" then
    warn_line("the app store could not be created: " .. tostring(store))
    return
end

local HttpService = game:GetService("HttpService")
local ok_promise, Promise = pcall(function()
    return require(CorePackages.Packages.Promise)
end)
if not ok_promise or type(Promise) ~= "table" or type(Promise.new) ~= "function" then
    warn_line("CorePackages.Packages.Promise is missing")
    return
end

-- The launcher calls this as `request(url, method, options)` and expects a
-- promise that resolves to the same response table RequestInternal hands its
-- callback. Resolve every completed exchange, including a non-2xx status: the
-- Lua network layer reads StatusCode itself.
local function request(url, method, options)
    return Promise.new(function(resolve, reject)
        if type(url) ~= "string" or url == "" then
            reject("empty request URL")
            return
        end
        options = options or {}
        local headers = options.headers or options.Headers or {}
        local outgoing = {
            Url = url,
            Method = method or "GET",
            Headers = headers,
        }
        local body = options.body or options.Body
        if body ~= nil then
            outgoing.Body = body
        end
        local ok, exchange = pcall(HttpService.RequestInternal, HttpService, outgoing)
        if not ok then
            reject(exchange)
            return
        end
        local started, error_message = pcall(function()
            exchange:Start(function(_success, response)
                resolve(response)
            end)
        end)
        if not started then
            reject(error_message)
        end
    end)
end

local ok_launch, launch = pcall(launch_factory, request)
if not ok_launch or type(launch) ~= "function" then
    warn_line("the launcher factory did not return a callable: " .. tostring(launch))
    return
end
local ok_call, error_message = pcall(launch, store)
if not ok_call then
    pcall(function() CoreGui:SetAttribute("RustbloxAppLauncher", "failed") end)
    warn_line("the launcher call failed: " .. tostring(error_message))
else
    pcall(function() CoreGui:SetAttribute("RustbloxAppLauncher", "launched") end)
end
"#;

/// Installs the launcher core script for the pinned app chunk.
///
/// Other versions are not installed: their module names or argument shapes
/// are not part of any public contract, so the host reports a warning rather
/// than guessing. The warning is returned for the caller to print.
pub fn install(
    engine: &mut Engine,
    version: &ClientVersion,
    patch: &rbx_coregui::app::AppPatch,
) -> Result<Vec<String>, EngineError> {
    if version.version() != PINNED_VERSION {
        return Ok(vec![format!(
            "the LuaApp launcher is only wired for the pinned {PINNED_VERSION} chunk"
        )]);
    }
    if !patch.has_compiled_modules() {
        return Ok(Vec::new());
    }
    let dom = engine.context().dom();
    let core = rbx_coregui::core_gui_root(dom.as_ref())
        .ok_or_else(|| EngineError::App("the app DataModel has no CoreGui".to_owned()))?;
    let scripts = core
        .find_first_child("CoreScripts", false)
        .ok_or_else(|| EngineError::App("the app DataModel has no CoreScripts".to_owned()))?;
    let script = dom
        .new_instance_with_parent("ModuleScript", Some(&scripts))
        .map_err(EngineError::Dom)?;
    script
        .set_name("RustbloxAppLauncher")
        .map_err(EngineError::Dom)?;
    script
        .load_property(
            "Source",
            Variant::ProtectedString(ProtectedString(LAUNCHER_SCRIPT.to_owned())),
        )
        .map_err(EngineError::Dom)?;
    engine.context_mut().queue_core_script_start(&script);
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launcher_is_gated_to_the_pinned_chunk() {
        let pinned = ClientVersion::pinned();
        assert_eq!(pinned.version(), PINNED_VERSION);
        let other = ClientVersion::from_upload("version-0000000000000000").unwrap();
        assert_ne!(other.version(), PINNED_VERSION);
    }

    #[test]
    fn the_script_uses_the_chunk_loader_and_request_bridge() {
        assert!(LAUNCHER_SCRIPT.contains("LuauForgeChunks"));
        assert!(LAUNCHER_SCRIPT.contains("loadModule"));
        assert!(LAUNCHER_SCRIPT.contains("RequestInternal"));
        assert!(LAUNCHER_SCRIPT.contains("createStore"));
        assert!(!LAUNCHER_SCRIPT.contains("resolveChunk(\"deferred\")"));
    }
}
