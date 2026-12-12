//! `RBXScriptSignal`, `RBXScriptConnection` and occurrence dispatch.

use std::cell::RefCell;
use std::hash::Hash;
use std::rc::Rc;

use mlua::{
    AnyUserData, Function, Lua, MetaMethod, UserData, UserDataFields, UserDataMethods, Value,
};
use rbx_dom::{Event, EventArgs, Signal, SignalKind, SignalTarget};
use rbx_variant::Ref;

use crate::error::ScriptError;
use crate::host::{
    self, ConnectionHandler, ConnectionRecord, DeferredJob, HostState, cancel_script,
    create_function_thread, next_depth, resume_thread,
};
use crate::instance_api::instance_value;

/// The identity of one script-visible signal.
#[derive(Debug, Clone)]
pub(crate) enum HostSignal {
    /// A tree-managed occurrence stream.
    Dom(Signal),
    /// A named class event (for example `BindableEvent.Event`).
    Named { instance: Ref, name: String },
    /// An event or marker signal of a host-owned object such as a `Tween`.
    Object { domain: u16, id: u64, name: String },
}

impl PartialEq for HostSignal {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Dom(left), Self::Dom(right)) => {
                left.target() == right.target() && left.kind() == right.kind()
            }
            (
                Self::Named {
                    instance: left_instance,
                    name: left_name,
                },
                Self::Named {
                    instance: right_instance,
                    name: right_name,
                },
            ) => left_instance == right_instance && left_name == right_name,
            (
                Self::Object {
                    domain: left_domain,
                    id: left_id,
                    name: left_name,
                },
                Self::Object {
                    domain: right_domain,
                    id: right_id,
                    name: right_name,
                },
            ) => left_domain == right_domain && left_id == right_id && left_name == right_name,
            _ => false,
        }
    }
}

impl Eq for HostSignal {}

impl std::hash::Hash for HostSignal {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self {
            Self::Dom(signal) => {
                0u8.hash(state);
                hash_signal_target(signal.target(), state);
                hash_signal_kind(signal.kind(), state);
            }
            Self::Named { instance, name } => {
                1u8.hash(state);
                instance.hash(state);
                name.hash(state);
            }
            Self::Object { domain, id, name } => {
                2u8.hash(state);
                domain.hash(state);
                id.hash(state);
                name.hash(state);
            }
        }
    }
}

fn hash_signal_target<H: std::hash::Hasher>(target: &SignalTarget, state: &mut H) {
    match target {
        SignalTarget::Instance { arena, referent } => {
            0u8.hash(state);
            arena.hash(state);
            referent.hash(state);
        }
        SignalTarget::CollectionService { arena } => {
            1u8.hash(state);
            arena.hash(state);
        }
    }
}

fn hash_signal_kind<H: std::hash::Hasher>(kind: &SignalKind, state: &mut H) {
    match kind {
        SignalKind::ChildAdded => 0u8.hash(state),
        SignalKind::ChildRemoved => 1u8.hash(state),
        SignalKind::DescendantAdded => 2u8.hash(state),
        SignalKind::DescendantRemoving => 3u8.hash(state),
        SignalKind::AncestryChanged => 4u8.hash(state),
        SignalKind::Changed => 5u8.hash(state),
        SignalKind::PropertyChanged(name) => {
            6u8.hash(state);
            name.hash(state);
        }
        SignalKind::AttributeChanged => 7u8.hash(state),
        SignalKind::AttributeChangedSignal(name) => {
            8u8.hash(state);
            name.hash(state);
        }
        SignalKind::Destroying => 9u8.hash(state),
        SignalKind::TagInstanceAdded(tag) => {
            10u8.hash(state);
            tag.hash(state);
        }
        SignalKind::TagInstanceRemoved(tag) => {
            11u8.hash(state);
            tag.hash(state);
        }
        SignalKind::TagAdded(tag) => {
            12u8.hash(state);
            tag.hash(state);
        }
        SignalKind::TagRemoved(tag) => {
            13u8.hash(state);
            tag.hash(state);
        }
        SignalKind::ServiceAdded => 14u8.hash(state),
    }
}

/// One `RBXScriptSignal` userdata.
pub(crate) struct SignalData {
    pub(crate) signal: HostSignal,
    pub(crate) host: Rc<RefCell<HostState>>,
}

/// One `RBXScriptConnection` userdata.
pub(crate) struct ConnectionData {
    pub(crate) id: u64,
    pub(crate) host: Rc<RefCell<HostState>>,
}

impl UserData for SignalData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "RBXScriptSignal");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |_, this, key: Value| {
            let key = match &key {
                Value::String(text) => text
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_string(),
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "attempt to index RBXScriptSignal with {}",
                        other.type_name()
                    )));
                }
            };
            if let Some(function) = this
                .host
                .borrow()
                .functions
                .signal_methods
                .get(key.as_str())
                .cloned()
            {
                return Ok(Value::Function(function));
            }
            if matches!(key.as_str(), "Wait" | "wait")
                && let Some(function) = this.host.borrow().signal_wait_method.clone()
            {
                return Ok(Value::Function(function));
            }
            Err(mlua::Error::RuntimeError(format!(
                "{key} is not a valid member of RBXScriptSignal"
            )))
        });
    }
}

impl UserData for ConnectionData {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_meta_field("__type", "RBXScriptConnection");
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Index, |_, this, key: Value| {
            let key = match &key {
                Value::String(text) => text
                    .to_str()
                    .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?
                    .to_string(),
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "attempt to index RBXScriptConnection with {}",
                        other.type_name()
                    )));
                }
            };
            if key == "Connected" {
                let state = this.host.borrow();
                let connected = state
                    .connection_records
                    .get(&this.id)
                    .is_some_and(|record| record.live)
                    || state.collision_subscriptions.contains_key(&this.id);
                drop(state);
                return Ok(Value::Boolean(connected));
            }
            if let Some(function) = this
                .host
                .borrow()
                .functions
                .connection_methods
                .get(key.as_str())
                .cloned()
            {
                return Ok(Value::Function(function));
            }
            Err(mlua::Error::RuntimeError(format!(
                "{key} is not a valid member of RBXScriptConnection"
            )))
        });
    }
}

/// Returns the cached signal userdata for a signal.
pub(crate) fn signal_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    signal: HostSignal,
) -> Result<AnyUserData, ScriptError> {
    let cached = host.borrow().signal_objects.get(&signal).cloned();
    if let Some(cached) = cached {
        return Ok(cached);
    }
    let value = lua.create_userdata(SignalData {
        signal: signal.clone(),
        host: Rc::clone(host),
    })?;
    host.borrow_mut()
        .signal_objects
        .insert(signal, value.clone());
    Ok(value)
}

fn signal_self(this: &AnyUserData) -> mlua::Result<(HostSignal, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<SignalData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an RBXScriptSignal".to_owned()))?;
    Ok((data.signal.clone(), Rc::clone(&data.host)))
}

fn connection_self(this: &AnyUserData) -> mlua::Result<(u64, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<ConnectionData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an RBXScriptConnection".to_owned()))?;
    Ok((data.id, Rc::clone(&data.host)))
}

/// Whether an occurrence of `signal` must be deferred.
fn is_deferred(host: &HostState, signal: &HostSignal) -> bool {
    if let HostSignal::Dom(dom) = signal
        && matches!(
            dom.kind(),
            SignalKind::TagAdded(_) | SignalKind::TagRemoved(_)
        )
    {
        return true;
    }
    match host.signal_behavior() {
        2 => true,
        3 => matches!(
            signal,
            HostSignal::Dom(dom)
                if matches!(
                    dom.kind(),
                    SignalKind::AncestryChanged
                        | SignalKind::ChildAdded
                        | SignalKind::ChildRemoved
                        | SignalKind::DescendantAdded
                        | SignalKind::DescendantRemoving
                )
        ),
        _ => false,
    }
}

/// Produces one occurrence of `signal`.
pub(crate) fn fire_signal(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    signal: HostSignal,
    args: Vec<Value>,
) -> Result<(), ScriptError> {
    let (snapshot, deferred, depth) = {
        let state = host.borrow();
        let snapshot = state.connections.get(&signal).cloned().unwrap_or_default();
        if snapshot.is_empty() {
            return Ok(());
        }
        let deferred = is_deferred(&state, &signal);
        let depth = next_depth(&state)?;
        (snapshot, deferred, depth)
    };
    if deferred {
        let mut state = host.borrow_mut();
        let script_context = state.script_context;
        let mut net_signals = Vec::new();
        for connection in snapshot {
            let Some(record) = state.connection_records.get_mut(&connection) else {
                continue;
            };
            if !record.live {
                continue;
            }
            let handler = match &record.handler {
                ConnectionHandler::Function(function) => function.clone(),
                ConnectionHandler::Waiter(thread) => {
                    let thread = *thread;
                    let once = record.once;
                    if once {
                        record.live = false;
                    }
                    let signal = record.signal.clone();
                    let args = args.clone();
                    if let Some(order) = state.connections.get_mut(&signal) {
                        order.retain(|candidate| *candidate != connection);
                    }
                    if once && !net_signals.contains(&signal) {
                        net_signals.push(signal.clone());
                    }
                    state.deferred.push_back(DeferredJob::ResumeWaiter {
                        connection,
                        thread,
                        args,
                    });
                    continue;
                }
            };
            let script = record.script;
            let suppress = matches!(
                &record.signal,
                HostSignal::Named { instance, name }
                    if name == "Error" && Some(*instance) == script_context
            );
            let signal = record.signal.clone();
            if record.once {
                record.live = false;
                if let Some(order) = state.connections.get_mut(&signal) {
                    order.retain(|candidate| *candidate != connection);
                }
                if !net_signals.contains(&signal) {
                    net_signals.push(signal.clone());
                }
            }
            state.deferred.push_back(DeferredJob::Call {
                connection,
                handler,
                args: args.clone(),
                depth,
                script,
                suppress_error_signal: suppress,
            });
        }
        drop(state);
        for signal in net_signals {
            let _ = crate::net::refresh_event_handler(host, &signal);
        }
        return Ok(());
    }
    let occurrence_depth = depth;
    let mut net_signals = Vec::new();
    for connection in snapshot {
        let action = {
            let mut state = host.borrow_mut();
            let Some(record) = state.connection_records.get_mut(&connection) else {
                continue;
            };
            if !record.live {
                continue;
            }
            let handler = match &record.handler {
                ConnectionHandler::Function(function) => Action::Call(
                    function.clone(),
                    record.script,
                    record.core,
                    record.signal.clone(),
                ),
                ConnectionHandler::Waiter(thread) => Action::Resume(*thread),
            };
            if record.once {
                record.kind_mark_dead();
                let signal = record.signal.clone();
                if let Some(order) = state.connections.get_mut(&signal) {
                    order.retain(|candidate| *candidate != connection);
                }
                if !net_signals.contains(&signal) {
                    net_signals.push(signal);
                }
            }
            handler
        };
        match action {
            Action::Call(function, script, core, signal) => {
                let mut start = vec![Value::Function(function)];
                start.extend(args.iter().cloned());
                let suppress = matches!(
                    &signal,
                    HostSignal::Named { instance, name }
                        if name == "Error" && Some(*instance) == host.borrow().script_context
                );
                let thread = create_function_thread(
                    lua,
                    host,
                    start,
                    occurrence_depth,
                    script,
                    false,
                    None,
                    Vec::new(),
                )?;
                if let Some(record) = host.borrow_mut().threads.get_mut(&thread) {
                    if suppress {
                        record.suppress_error_signal = true;
                    }
                    if core {
                        record.core = true;
                    }
                }
                resume_thread(lua, host, thread, mlua::MultiValue::new(), None)?;
            }
            Action::Resume(thread) => {
                resume_thread(
                    lua,
                    host,
                    thread,
                    mlua::MultiValue::from_vec(args.clone()),
                    None,
                )?;
            }
        }
    }
    for signal in net_signals {
        let _ = crate::net::refresh_event_handler(host, &signal);
    }
    Ok(())
}

enum Action {
    Call(Function, Option<Ref>, bool, HostSignal),
    Resume(u64),
}

impl ConnectionRecord {
    fn kind_mark_dead(&mut self) {
        self.live = false;
    }
}

/// Produces a named event occurrence on an instance.
pub(crate) fn fire_named(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: Ref,
    name: &str,
    args: Vec<Value>,
) -> Result<(), ScriptError> {
    fire_signal(
        lua,
        host,
        HostSignal::Named {
            instance,
            name: name.to_owned(),
        },
        args,
    )
}

/// Produces a tree signal occurrence synthesized by the host.
pub(crate) fn fire_dom_signal(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    signal: Signal,
    args: Vec<Value>,
) -> Result<(), ScriptError> {
    fire_signal(lua, host, HostSignal::Dom(signal), args)
}

/// Dispatches one recorded tree occurrence.
pub(crate) fn dispatch_dom_event(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    event: &Event,
) -> Result<(), ScriptError> {
    let (deliver, args) = occurrence_args(lua, host, event)?;
    if deliver {
        let signal = HostSignal::Dom(event.signal().clone());
        fire_signal(lua, host, signal, args)?;
    }
    crate::tool_api::dispatch_dom_event(lua, host, event)?;
    host::wake_child_waits(lua, host, event)?;
    if matches!(event.signal().kind(), SignalKind::Destroying)
        && let SignalTarget::Instance { referent, .. } = event.signal().target()
    {
        let referent = *referent;
        host.borrow_mut().destroyed.insert(referent);
        disconnect_instance(host, referent)?;
        crate::net::instance_destroyed(host, referent);
        crate::api::instance_destroyed(host, referent);
        host.borrow_mut().instance_metatables.remove(&referent);
        cancel_script(lua, host, referent)?;
        crate::require::destroy_module(lua, host, referent)?;
    }
    Ok(())
}

/// Returns whether the script signal fires and its arguments.
///
/// `ValueBase.Changed` is the one occurrence whose arguments differ from the
/// tree event: it fires only for `Value` and carries the new value instead of
/// the property name (Creator Hub, `Object.Changed` and `ValueBase` pages).
fn occurrence_args(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    event: &Event,
) -> Result<(bool, Vec<Value>), ScriptError> {
    let SignalTarget::Instance { referent, .. } = event.signal().target() else {
        return Ok((true, event_args(lua, host, event.args())?));
    };
    if !matches!(event.signal().kind(), SignalKind::Changed) {
        return Ok((true, event_args(lua, host, event.args())?));
    }
    let Some(instance) = host.borrow().instance(*referent) else {
        return Ok((true, event_args(lua, host, event.args())?));
    };
    let (is_value_base, default) = {
        let state = host.borrow();
        (
            state.metadata.inherits(instance.class_name(), "ValueBase"),
            state
                .metadata
                .default_property(instance.class_name(), "Value"),
        )
    };
    if !is_value_base {
        return Ok((true, event_args(lua, host, event.args())?));
    }
    let EventArgs::Changed(name) = event.args() else {
        return Ok((true, event_args(lua, host, event.args())?));
    };
    if name != "Value" {
        return Ok((false, Vec::new()));
    }
    let Some(value) = instance.get_property("Value").or(default) else {
        return Ok((false, Vec::new()));
    };
    let value = crate::convert::variant_to_lua(lua, host, &value)?;
    Ok((true, vec![value]))
}

fn event_args(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    args: &EventArgs,
) -> Result<Vec<Value>, ScriptError> {
    Ok(match args {
        EventArgs::None => Vec::new(),
        EventArgs::Instance(referent) => vec![instance_argument(lua, host, Some(*referent))?],
        EventArgs::Ancestry { child, parent } => vec![
            instance_argument(lua, host, Some(*child))?,
            instance_argument(lua, host, *parent)?,
        ],
        EventArgs::Changed(name) => vec![Value::String(lua.create_string(name)?)],
        EventArgs::AttributeChanged(name) => vec![Value::String(lua.create_string(name)?)],
        EventArgs::Tag(tag) => vec![Value::String(lua.create_string(tag)?)],
    })
}

fn instance_argument(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    referent: Option<Ref>,
) -> Result<Value, ScriptError> {
    match referent {
        Some(referent) => {
            let instance = host.borrow().instance(referent);
            match instance {
                Some(instance) => Ok(Value::UserData(instance_value(lua, host, &instance)?)),
                None => Ok(Value::Nil),
            }
        }
        None => Ok(Value::Nil),
    }
}

/// Disconnects every connection attached to an instance without cancelling
/// already queued invocations.
fn disconnect_instance(host: &Rc<RefCell<HostState>>, referent: Ref) -> Result<(), ScriptError> {
    let mut signals = Vec::new();
    {
        let mut state = host.borrow_mut();
        let disconnected: Vec<(u64, HostSignal)> = state
            .connection_records
            .iter()
            .filter(|(_, record)| signal_owner(&record.signal) == Some(referent))
            .map(|(connection, record)| (*connection, record.signal.clone()))
            .collect();
        for (connection, signal) in disconnected {
            if let Some(record) = state.connection_records.get_mut(&connection) {
                record.live = false;
            }
            if let Some(order) = state.connections.get_mut(&signal) {
                order.retain(|candidate| *candidate != connection);
            }
            if !signals.contains(&signal) {
                signals.push(signal);
            }
        }
    }
    for signal in signals {
        let _ = crate::net::refresh_event_handler(host, &signal);
    }
    Ok(())
}

fn signal_owner(signal: &HostSignal) -> Option<Ref> {
    match signal {
        HostSignal::Dom(dom) => match dom.target() {
            SignalTarget::Instance { referent, .. } => Some(*referent),
            SignalTarget::CollectionService { .. } => None,
        },
        HostSignal::Named { instance, .. } => Some(*instance),
        HostSignal::Object { .. } => None,
    }
}

fn register_connection(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    signal: HostSignal,
    handler: ConnectionHandler,
    once: bool,
) -> Result<AnyUserData, ScriptError> {
    let (script, core) = {
        let state = host.borrow();
        (state.current_script(), state.is_core_script_current())
    };
    let net_signal = signal.clone();
    let mut state = host.borrow_mut();
    let id = state.next_connection;
    state.next_connection += 1;
    state
        .connections
        .entry(signal.clone())
        .or_default()
        .push(id);
    state.connection_records.insert(
        id,
        ConnectionRecord {
            signal,
            handler,
            once,
            live: true,
            script,
            core,
        },
    );
    drop(state);
    crate::net::refresh_event_handler(host, &net_signal)?;
    Ok(lua.create_userdata(ConnectionData {
        id,
        host: Rc::clone(host),
    })?)
}

/// Removes a connection and its pending deferred invocations.
fn disconnect(host: &Rc<RefCell<HostState>>, id: u64) {
    let mut state = host.borrow_mut();
    if state.collision_subscriptions.remove(&id).is_some() {
        return;
    }
    let Some(record) = state.connection_records.get_mut(&id) else {
        return;
    };
    if !record.live {
        return;
    }
    record.live = false;
    let signal = record.signal.clone();
    if let Some(order) = state.connections.get_mut(&signal) {
        order.retain(|candidate| *candidate != id);
    }
    state.deferred.retain(|job| match job {
        DeferredJob::Call { connection, .. } | DeferredJob::ResumeWaiter { connection, .. } => {
            *connection != id
        }
        _ => true,
    });
    drop(state);
    let _ = crate::net::refresh_event_handler(host, &signal);
}

/// Registers a hidden wait connection for the current thread.
pub(crate) fn wait_begin(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    signal: HostSignal,
) -> Result<(), ScriptError> {
    let thread = lua.current_thread();
    let id = {
        let state = host.borrow();
        host::thread_id(&state, &thread).ok_or(ScriptError::InvalidThreadState(
            "Wait must be called from a script thread",
        ))?
    };
    register_connection(lua, host, signal, ConnectionHandler::Waiter(id), true)?;
    Ok(())
}

/// Installs signal and connection member functions.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let connect = lua.create_function(|lua, (this, handler): (AnyUserData, Value)| {
        let (signal, host) = signal_self(&this)?;
        let function = expect_function(&handler, "Connect")?;
        let connection = register_connection(
            lua,
            &host,
            signal,
            ConnectionHandler::Function(function),
            false,
        )?;
        Ok(Value::UserData(connection))
    })?;
    let once = lua.create_function(|lua, (this, handler): (AnyUserData, Value)| {
        let (signal, host) = signal_self(&this)?;
        let function = expect_function(&handler, "Once")?;
        let connection = register_connection(
            lua,
            &host,
            signal,
            ConnectionHandler::Function(function),
            true,
        )?;
        Ok(Value::UserData(connection))
    })?;
    let connect_parallel = lua.create_function(|lua, (this, handler): (AnyUserData, Value)| {
        let (signal, host) = signal_self(&this)?;
        require_actor(&host)?;
        let function = expect_function(&handler, "ConnectParallel")?;
        let connection = register_connection(
            lua,
            &host,
            signal,
            ConnectionHandler::Function(function),
            false,
        )?;
        Ok(Value::UserData(connection))
    })?;
    let disconnect_function = lua.create_function(|_, this: AnyUserData| {
        let (id, host) = connection_self(&this)?;
        disconnect(&host, id);
        Ok(())
    })?;
    let wait_begin_function = lua.create_function(|lua, this: AnyUserData| {
        let (signal, host) = signal_self(&this)?;
        wait_begin(lua, &host, signal)?;
        Ok(())
    })?;
    let mut state = host.borrow_mut();
    state
        .functions
        .signal_methods
        .insert("Connect", connect.clone());
    state.functions.signal_methods.insert("connect", connect);
    state.functions.signal_methods.insert("Once", once);
    state
        .functions
        .signal_methods
        .insert("ConnectParallel", connect_parallel.clone());
    state
        .functions
        .signal_methods
        .insert("connectParallel", connect_parallel);
    state
        .functions
        .connection_methods
        .insert("Disconnect", disconnect_function.clone());
    state
        .functions
        .connection_methods
        .insert("disconnect", disconnect_function);
    state.functions.signal_wait_begin = Some(wait_begin_function);
    Ok(())
}

fn expect_function(value: &Value, member: &str) -> mlua::Result<Function> {
    match value {
        Value::Function(function) => Ok(function.clone()),
        other => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #1 to '{member}' (function expected, got {})",
            other.type_name()
        ))),
    }
}

/// Ensures the currently running script descends from an `Actor`.
fn require_actor(host: &Rc<RefCell<HostState>>) -> mlua::Result<()> {
    if actor_script(host) {
        Ok(())
    } else {
        Err(mlua::Error::RuntimeError(
            "the script must descend from an Actor for this operation".to_owned(),
        ))
    }
}

/// Whether the current thread's script descends from an `Actor`.
pub(crate) fn actor_script(host: &Rc<RefCell<HostState>>) -> bool {
    let state = host.borrow();
    let Some(script) = state
        .active
        .last()
        .and_then(|id| state.threads.get(id))
        .and_then(|thread| thread.script)
    else {
        return false;
    };
    let Some(instance) = state.instance(script) else {
        return false;
    };
    let mut current = instance.parent();
    while let Some(node) = current {
        let class = node.class_name();
        if crate::host::is_a(state.metadata.as_ref(), class, "Actor") {
            return true;
        }
        current = node.parent();
    }
    false
}
