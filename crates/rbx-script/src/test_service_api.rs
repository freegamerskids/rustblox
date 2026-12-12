//! The `TestService` surface for a live play session.
//!
//! The public class reference
//! (`https://create.roblox.com/docs/reference/engine/classes/TestService`)
//! documents the five-member test runner (`RegisterSuite`, `RegisterTest`,
//! `ListTests`, `ResetTestRegistry`, `RunTestsAsync`) and states where it can
//! run: `TestService.Enabled` is `true` only while playtesting in Studio or on
//! a Team Test server, and every test API throws in Edit mode, the command
//! bar and live servers. This host is a live play session, so `Enabled` is
//! `false` and each test API raises the engine's own message:
//!
//! ```text
//! TestService:RegisterTest only works while playtesting (press Play/Run in
//! Studio) or on a Team Test server -- not in Edit mode or the command bar.
//! (TestService.Enabled is false here.)
//! ```
//!
//! The legacy assertion helpers that Studio test code calls from inside a
//! test (`Check`, `Require`, `Error`, `Fail`, `Warn`, `Message`, `Checkpoint`)
//! have dedicated local behaviour: they validate their typed arguments and
//! produce the same observable error or output the reference documents. The
//! Studio-only capture, profiling and test-control members are part of the
//! same disabled test session, so they raise the disabled message too.
//! `isFeatureEnabled(name)` answers from the engine feature table and the
//! run's fast flags.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Lua, Value};

use crate::error::{OutputKind, OutputRecord, ScriptError};
use crate::flags::FlagValue;
use crate::host::HostState;
use crate::instance_api::InstanceData;

/// The message every test-session member raises in a live session.
///
/// This is the reference client's message, with the member name prefixed.
fn disabled(member: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "TestService:{member} only works while playtesting (press Play/Run in Studio) \
         or on a Team Test server -- not in Edit mode or the command bar. \
         (TestService.Enabled is false here.)"
    ))
}

/// Requires a `TestService` receiver.
fn test_service(this: &AnyUserData, member: &str) -> mlua::Result<()> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects a TestService")))?;
    if data.instance.class_name() != "TestService" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a TestService method"
        )));
    }
    Ok(())
}

/// Pushes one output line produced by a legacy assertion helper.
fn emit(host: &Rc<RefCell<HostState>>, kind: OutputKind, text: String) {
    host.borrow_mut().output.push(OutputRecord { kind, text });
}

/// Installs the `TestService` member functions into the context.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let mut methods: Vec<(&'static str, mlua::Function)> = Vec::new();

    // The legacy assertion helpers run inside Studio tests but are plain
    // local behaviour: they validate their arguments and raise or print.
    let check = lua.create_function(
        move |_,
              (this, condition, description, _source, _line): (
            AnyUserData,
            bool,
            String,
            Option<Value>,
            Option<i64>,
        )| {
            test_service(&this, "Check")?;
            if condition {
                return Ok(());
            }
            Err(mlua::Error::RuntimeError(format!(
                "Check failed: {description}"
            )))
        },
    )?;
    let require = lua.create_function(
        move |_,
              (this, condition, description, _source, _line): (
            AnyUserData,
            bool,
            String,
            Option<Value>,
            Option<i64>,
        )| {
            test_service(&this, "Require")?;
            if condition {
                return Ok(());
            }
            Err(mlua::Error::RuntimeError(format!(
                "Require failed: {description}"
            )))
        },
    )?;
    let error = lua.create_function(
        move |_,
              (this, description, _source, _line): (
            AnyUserData,
            String,
            Option<Value>,
            Option<i64>,
        )| {
            test_service(&this, "Error")?;
            Err::<(), _>(mlua::Error::RuntimeError(description))
        },
    )?;
    let fail = lua.create_function(
        move |_,
              (this, description, _source, _line): (
            AnyUserData,
            String,
            Option<Value>,
            Option<i64>,
        )| {
            test_service(&this, "Fail")?;
            Err::<(), _>(mlua::Error::RuntimeError(description))
        },
    )?;
    let warn_host = Rc::clone(host);
    let warn = lua.create_function(
        move |_,
              (this, condition, description, _source, _line): (
            AnyUserData,
            bool,
            String,
            Option<Value>,
            Option<i64>,
        )| {
            test_service(&this, "Warn")?;
            if !condition {
                emit(
                    &warn_host,
                    OutputKind::Warn,
                    format!("Warn failed: {description}"),
                );
            }
            Ok(())
        },
    )?;
    let message_host = Rc::clone(host);
    let message =
        lua.create_function(
            move |_,
                  (this, text, _source, _line): (
                AnyUserData,
                String,
                Option<Value>,
                Option<i64>,
            )| {
                test_service(&this, "Message")?;
                emit(&message_host, OutputKind::Print, text);
                Ok(())
            },
        )?;
    let checkpoint_host = Rc::clone(host);
    let checkpoint =
        lua.create_function(
            move |_,
                  (this, text, _source, _line): (
                AnyUserData,
                String,
                Option<Value>,
                Option<i64>,
            )| {
                test_service(&this, "Checkpoint")?;
                emit(&checkpoint_host, OutputKind::Print, text);
                Ok(())
            },
        )?;
    let done = lua.create_function(move |_, this: AnyUserData| {
        test_service(&this, "Done")?;
        Ok(())
    })?;
    let scope_time = lua.create_function(move |_, this: AnyUserData| {
        test_service(&this, "ScopeTime")?;
        Err::<Value, _>(disabled("ScopeTime"))
    })?;
    let take_snapshot = lua.create_function(
        move |_, (this, _name, _source): (AnyUserData, String, Option<Value>)| {
            test_service(&this, "TakeSnapshot")?;
            Err::<(), _>(disabled("TakeSnapshot"))
        },
    )?;
    let feature_enabled_host = Rc::clone(host);
    let feature_enabled = lua.create_function(move |_, (this, name): (AnyUserData, String)| {
        test_service(&this, "isFeatureEnabled")?;
        // Engine features and fast flags are two stores over the same notion
        // in the reference (its engine features *are* the `FFlagEngine*`
        // family), so an enabled feature in either answers true.
        let host = feature_enabled_host.borrow();
        if host.flags.engine_feature(&name) {
            return Ok(true);
        }
        Ok(matches!(
            host.flags.effective(&name),
            Some(FlagValue::Bool(true))
        ))
    })?;

    // Members of the disabled test session.
    macro_rules! disabled_member {
        ($member:literal, $args:ty) => {{
            let function = lua.create_function(move |_, (this, ..): $args| {
                test_service(&this, $member)?;
                Err::<Value, _>(disabled($member))
            })?;
            methods.push(($member, function));
        }};
    }
    disabled_member!("RegisterTest", (AnyUserData, Value, Value, Option<Value>));
    disabled_member!("RegisterSuite", (AnyUserData, Value, Option<Value>));
    disabled_member!("RegisterTestLegacy", (AnyUserData, Option<Value>));
    disabled_member!("ListTests", (AnyUserData,));
    disabled_member!("ResetTestRegistry", (AnyUserData,));
    disabled_member!("RunTestsAsync", (AnyUserData, Option<Value>));
    disabled_member!("GetTestControls", (AnyUserData, String));
    disabled_member!("GetTestControlSchema", (AnyUserData, String));
    disabled_member!("SetTestControl", (AnyUserData, String, String, Value));
    disabled_member!("ResetTestControl", (AnyUserData, String, String));
    disabled_member!("FetchTestControlsAsync", (AnyUserData, String));
    disabled_member!(
        "RequestValidationAsync",
        (AnyUserData, String, String, Value)
    );
    disabled_member!("StartTestSession", (AnyUserData,));
    disabled_member!("StopTestSession", (AnyUserData,));
    disabled_member!("getTestSessionProviderStats", (AnyUserData, String));
    disabled_member!(
        "SignalProfilingCapture",
        (AnyUserData, String, Option<Value>)
    );
    disabled_member!("SignalProfilingStart", (AnyUserData, String, Option<Value>));
    disabled_member!("SignalProfilingStop", (AnyUserData, String));
    disabled_member!(
        "CaptureScreenshotAsync",
        (AnyUserData, String, Option<Value>)
    );
    disabled_member!(
        "StartAudioCaptureAsync",
        (AnyUserData, String, Option<Value>)
    );
    disabled_member!("StopAudioCaptureAsync", (AnyUserData,));
    disabled_member!(
        "StartVideoCaptureAsync",
        (AnyUserData, String, Option<Value>)
    );
    disabled_member!("StopVideoCaptureAsync", (AnyUserData,));

    methods.push(("Check", check));
    methods.push(("Require", require));
    methods.push(("Error", error));
    methods.push(("Fail", fail));
    methods.push(("Warn", warn));
    methods.push(("Message", message));
    methods.push(("Checkpoint", checkpoint));
    methods.push(("Done", done));
    methods.push(("ScopeTime", scope_time));
    methods.push(("TakeSnapshot", take_snapshot));
    methods.push(("isFeatureEnabled", feature_enabled));

    let mut state = host.borrow_mut();
    for (name, function) in methods {
        state
            .functions
            .service_methods
            .insert(("TestService".to_owned(), name.to_owned()), function);
    }
    Ok(())
}
