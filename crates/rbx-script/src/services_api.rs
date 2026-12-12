//! Host wiring for the server data services.
//!
//! Every method is a Rust "begin" function wrapped by a small Luau trampoline
//! that yields through the scheduler when the provider reports a queued
//! request. Parked calls are retried when service time advances; the retry
//! keeps the converted arguments so the provider sees the paid variant of the
//! same request. The provider itself is installed by the integration layer.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Table, Value};
use rbx_dom::Instance;
use rbx_variant::{Ref, Variant};

use crate::ScriptContextKind;
use crate::enum_api;
use crate::error::{IntoLuaResult, ScriptError};
use crate::host::{self, ConnectionHandler, ConnectionRecord, HostState, flush};
use crate::instance_api::{self, InstanceData};
use crate::services::{
    self, DataStoreProvider, HttpResponseView, KeyInfo, MemoryHashMapUpdate, MemoryRangeBound,
    MemorySortKey, MemorySortedUpdate, MemoryStoreProvider, MemoryUpdateDecision, MessageDelivery,
    MessagingProvider, PageState, PromptEventKind, Retry, ServiceCallResult, ServiceCharge,
    ServiceError, ServiceEvent, ServiceKey, ServicePages, ServiceRuntime, ServiceTable,
    ServiceTicket, ServiceUpdateDecision, ServiceUpdateOutcome, ServiceValue, ServiceWait,
    StoreIdentity, Subscription, TeleportAsyncOutcome,
};
use crate::signal_api::{self, HostSignal};

/// The signal domain used for messaging subscription connections.
const SUBSCRIPTION_DOMAIN: u16 = 0x7300;

/// The Luau trampoline shared by every service method.
const SERVICE_WRAPPER: &str = r#"
return function(begin_call, wait)
    return function(...)
        local packed = begin_call(...)
        if packed == nil then
            packed = wait()
        end
        if packed.err ~= nil then
            error(packed.err, 0)
        end
        return table.unpack(packed, 1, packed.n)
    end
end
"#;

/// Wraps a host method so `pcall` receives its error text alone.
///
/// The service trampoline raises `error(text, 0)` for the same reason: a Rust
/// function returning `Err` reaches Luau with the engine's location prefix and
/// a traceback. Methods that are not parked on the service scheduler use this
/// guard so their typed failures read exactly like the reference messages.
pub(crate) fn error_guard(lua: &Lua, function: Function) -> mlua::Result<Function> {
    let factory: Function = lua
        .load(
            r#"
return function(inner)
    return function(...)
        local results = table.pack(pcall(inner, ...))
        if not results[1] then
            local text = tostring(results[2])
            local newline = string.find(text, "\n", 1, true)
            if newline then
                text = string.sub(text, 1, newline - 1)
            end
            local prefix = "runtime error: "
            if string.sub(text, 1, #prefix) == prefix then
                text = string.sub(text, #prefix + 1)
            end
            error(text, 0)
        end
        return table.unpack(results, 2, results.n)
    end
end
"#,
        )
        .eval()?;
    factory.call(function)
}

/// Returns the installed runtime, if any.
fn runtime(host: &Rc<RefCell<HostState>>) -> Option<Rc<dyn ServiceRuntime>> {
    host.borrow().services.clone()
}

fn now_ms(host: &Rc<RefCell<HostState>>) -> mlua::Result<i64> {
    runtime(host)
        .map(|runtime| runtime.now_ms())
        .ok_or_else(|| mlua::Error::RuntimeError("service time is not available".to_owned()))
}

fn datastore(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<dyn DataStoreProvider>> {
    if host.borrow().kind == ScriptContextKind::Client {
        return Err(mlua::Error::RuntimeError(
            "DataStoreService: data stores are only accessible from the server".to_owned(),
        ));
    }
    if host.borrow().service_host.inaccessible() {
        return Err(mlua::Error::RuntimeError(
            "401: Request failed. DataModel is inaccessible while the experience is shutting down."
                .to_owned(),
        ));
    }
    runtime(host)
        .and_then(|runtime| runtime.data_store())
        .ok_or_else(|| mlua::Error::RuntimeError("DataStoreService is not installed".to_owned()))
}

fn memorystore(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<dyn MemoryStoreProvider>> {
    if host.borrow().kind == ScriptContextKind::Client {
        return Err(mlua::Error::RuntimeError(
            "MemoryStoreService: memory stores are only accessible from the server".to_owned(),
        ));
    }
    runtime(host)
        .and_then(|runtime| runtime.memory_store())
        .ok_or_else(|| mlua::Error::RuntimeError("MemoryStoreService is not installed".to_owned()))
}

fn messaging(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<dyn MessagingProvider>> {
    if host.borrow().kind == ScriptContextKind::Client {
        return Err(mlua::Error::RuntimeError(
            "MessagingService: cross-server messaging is only accessible from the server"
                .to_owned(),
        ));
    }
    runtime(host)
        .and_then(|runtime| runtime.messaging())
        .ok_or_else(|| mlua::Error::RuntimeError("MessagingService is not installed".to_owned()))
}

fn http(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<dyn services::HttpProvider>> {
    runtime(host)
        .and_then(|runtime| runtime.http())
        .ok_or_else(|| mlua::Error::RuntimeError("HttpService is not installed".to_owned()))
}

fn teleport(host: &Rc<RefCell<HostState>>) -> mlua::Result<Rc<dyn services::TeleportProvider>> {
    runtime(host)
        .and_then(|runtime| runtime.teleport())
        .ok_or_else(|| mlua::Error::RuntimeError("TeleportService is not installed".to_owned()))
}

fn marketplace(
    host: &Rc<RefCell<HostState>>,
) -> mlua::Result<Rc<dyn services::MarketplaceProvider>> {
    runtime(host)
        .and_then(|runtime| runtime.marketplace())
        .ok_or_else(|| mlua::Error::RuntimeError("MarketplaceService is not installed".to_owned()))
}

fn runtime_error(error: ServiceError) -> mlua::Error {
    mlua::Error::RuntimeError(error.to_string())
}

fn type_error(method: &str, position: usize, expected: &str, got: &Value) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "invalid argument #{position} to '{method}' ({expected} expected, got {})",
        got.type_name()
    ))
}

/// A required string argument.
fn arg_string(method: &str, position: usize, value: &Value) -> mlua::Result<Vec<u8>> {
    match value {
        Value::String(text) => Ok(text.as_bytes().to_vec()),
        other => Err(type_error(method, position, "string", other)),
    }
}

/// A required UTF-8 string argument.
fn arg_utf8(method: &str, position: usize, value: &Value) -> mlua::Result<String> {
    let bytes = arg_string(method, position, value)?;
    String::from_utf8(bytes).map_err(|_| {
        mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{method}' (string is not valid UTF-8)"
        ))
    })
}

/// An optional string argument with a default.
fn arg_optional_string(
    method: &str,
    position: usize,
    value: &Value,
    default: &str,
) -> mlua::Result<String> {
    match value {
        Value::Nil => Ok(default.to_owned()),
        Value::String(text) => Ok(String::from_utf8(text.as_bytes().to_vec()).map_err(|_| {
            mlua::Error::RuntimeError(format!(
                "invalid argument #{position} to '{method}' (string is not valid UTF-8)"
            ))
        })?),
        other => Err(type_error(method, position, "string", other)),
    }
}

/// A boolean argument with a default.
fn arg_bool_default(
    method: &str,
    position: usize,
    value: &Value,
    default: bool,
) -> mlua::Result<bool> {
    match value {
        Value::Nil => Ok(default),
        Value::Boolean(value) => Ok(*value),
        other => Err(type_error(method, position, "boolean", other)),
    }
}

/// A finite number argument.
fn arg_number(method: &str, position: usize, value: &Value) -> mlua::Result<f64> {
    match value {
        Value::Integer(value) => Ok(*value as f64),
        Value::Number(value) => Ok(*value),
        other => Err(type_error(method, position, "number", other)),
    }
}

/// An optional integral number argument.
fn arg_optional_integer(method: &str, position: usize, value: &Value) -> mlua::Result<Option<i64>> {
    match value {
        Value::Nil => Ok(None),
        Value::Integer(value) => Ok(Some(*value)),
        Value::Number(value) if value.is_finite() && value.fract() == 0.0 => {
            Ok(Some(*value as i64))
        }
        other => Err(type_error(method, position, "number", other)),
    }
}

/// A required integral number argument.
fn arg_integer(method: &str, position: usize, value: &Value) -> mlua::Result<i64> {
    arg_optional_integer(method, position, value)?
        .ok_or_else(|| type_error(method, position, "number", value))
}

/// Converts a user id array argument.
fn arg_user_ids(
    provider: &Rc<dyn DataStoreProvider>,
    method: &str,
    position: usize,
    value: &Value,
) -> mlua::Result<Vec<u64>> {
    let table = match value {
        Value::Nil => return Ok(Vec::new()),
        Value::Table(table) => table,
        _ => {
            let _ = (method, position);
            return Err(mlua::Error::RuntimeError(
                "513: Attribute userId format is invalid.".to_owned(),
            ));
        }
    };
    let mut ids = Vec::new();
    for item in table.clone().sequence_values::<Value>() {
        let item = item?;
        let number = match &item {
            Value::Integer(number) => *number as f64,
            Value::Number(number) => *number,
            _ => {
                return Err(runtime_error(ServiceError::new(
                    "513: Attribute userId format is invalid.",
                )));
            }
        };
        if !number.is_finite() || number.fract() != 0.0 || number < 0.0 {
            return Err(runtime_error(ServiceError::new(
                "513: Attribute userId format is invalid.",
            )));
        }
        ids.push(number as u64);
    }
    provider.validate_user_ids(&ids).map_err(runtime_error)?;
    let _ = (method, position);
    Ok(ids)
}

/// Converts a Luau table into the provider table model.
fn table_to_service_table(
    host: &Rc<RefCell<HostState>>,
    table: &Table,
) -> mlua::Result<ServiceTable> {
    let mut converted = ServiceTable::new();
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        let key = match key {
            Value::Integer(number) => Some(ServiceKey::number(number as f64)),
            Value::Number(number) => Some(ServiceKey::number(number)),
            Value::String(text) => Some(ServiceKey::string(text.as_bytes().to_vec())),
            Value::Nil => None,
            _ => Some(ServiceKey::Unsupported),
        };
        if let Some(key) = key {
            converted.insert(key, services::lua_to_service(host, &value)?);
        }
    }
    Ok(converted)
}

/// Reads a boolean property from a fresh instance, with a default.
fn instance_bool(instance: &Instance, name: &str, default: bool) -> bool {
    match instance.get_property(name) {
        Some(Variant::Bool(value)) => value,
        Some(Variant::Int32(value)) => value != 0,
        _ => default,
    }
}

/// Reads the identity of a data-store object.
fn store_identity(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
) -> mlua::Result<StoreIdentity> {
    host.borrow()
        .service_host
        .store_identities
        .get(&instance.referent())
        .cloned()
        .ok_or_else(|| mlua::Error::RuntimeError("invalid data store object".to_owned()))
}

/// Wraps one begin function in the yielding trampoline.
fn wrap(lua: &Lua, wait: &Function, begin: Function) -> mlua::Result<Function> {
    let factory: Function = lua.load(SERVICE_WRAPPER).eval()?;
    factory.call((begin, wait.clone()))
}

/// Builds a fresh Luau array from service values.
fn values_table(lua: &Lua, values: &[ServiceValue]) -> mlua::Result<Value> {
    let table = lua.create_table()?;
    for (index, value) in values.iter().enumerate() {
        table.set(index + 1, services::service_to_lua(lua, value)?)?;
    }
    Ok(Value::Table(table))
}

/// Builds a page object attached to the host.
fn page_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    class: &str,
    pages: &ServicePages,
) -> mlua::Result<Value> {
    let dom = host.borrow().dom.clone();
    let instance = dom
        .create_for_load(class)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    host.borrow_mut()
        .service_host
        .pages
        .insert(instance.referent(), PageState::new(pages));
    let value = instance_api::instance_value(lua, host, &instance)?;
    Ok(Value::UserData(value))
}

/// Builds a page object and packs it for the method trampoline.
fn page_pack(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    class: &str,
    pages: &ServicePages,
) -> mlua::Result<Value> {
    services::pack(lua, [page_value(lua, host, class, pages)?])
}

/// The page state behind a page instance.
fn page_state(host: &Rc<RefCell<HostState>>, instance: &Instance) -> Option<PageState> {
    host.borrow()
        .service_host
        .pages
        .get(&instance.referent())
        .cloned()
}

/// Creates or reuses a data-store object.
fn store_object(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    class: &str,
    identity: StoreIdentity,
    map_key: (String, String, bool),
) -> mlua::Result<Value> {
    if let Some(referent) = host.borrow().service_host.stores.get(&map_key).copied()
        && let Some(instance) = host.borrow().instance(referent)
    {
        let value = instance_api::instance_value(lua, host, &instance)?;
        return services::pack(lua, [Value::UserData(value)]);
    }
    let dom = host.borrow().dom.clone();
    let instance = dom
        .create_for_load(class)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    if let StoreIdentity::Standard { name, .. } = &identity {
        instance
            .set_name(name)
            .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    }
    let referent = instance.referent();
    {
        let mut state = host.borrow_mut();
        state
            .service_host
            .store_identities
            .insert(referent, identity);
        state.service_host.stores.insert(map_key, referent);
    }
    let value = instance_api::instance_value(lua, host, &instance)?;
    services::pack(lua, [Value::UserData(value)])
}

/// Creates or reuses an ordered-store object.
fn ordered_store_object(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    name: &str,
    scope: &str,
) -> mlua::Result<Value> {
    let key = (name.to_owned(), scope.to_owned());
    if let Some(referent) = host.borrow().service_host.ordered_stores.get(&key).copied()
        && let Some(instance) = host.borrow().instance(referent)
    {
        let value = instance_api::instance_value(lua, host, &instance)?;
        return services::pack(lua, [Value::UserData(value)]);
    }
    let dom = host.borrow().dom.clone();
    let instance = dom
        .create_for_load("OrderedDataStore")
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    instance
        .set_name(name)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    let referent = instance.referent();
    {
        let mut state = host.borrow_mut();
        state.service_host.store_identities.insert(
            referent,
            StoreIdentity::Ordered {
                name: name.to_owned(),
                scope: scope.to_owned(),
            },
        );
        state.service_host.ordered_stores.insert(key, referent);
    }
    let value = instance_api::instance_value(lua, host, &instance)?;
    services::pack(lua, [Value::UserData(value)])
}

/// Parks a call for retry once its ticket completes.
fn park_queued(host: &Rc<RefCell<HostState>>, thread: u64, ticket: ServiceTicket, retry: Retry) {
    host.borrow_mut().service_host.waits.push(ServiceWait {
        thread,
        ticket: Some(ticket),
        due_ms: None,
        retry,
    });
}

/// The scheduler thread that called the current begin function.
fn current_thread(host: &Rc<RefCell<HostState>>) -> mlua::Result<u64> {
    host.borrow()
        .current_thread()
        .ok_or_else(|| mlua::Error::RuntimeError("service call outside a script thread".to_owned()))
}

/// Reads `UseCache` from a `DataStoreGetOptions`, defaulting to true.
fn use_cache_option(host: &Rc<RefCell<HostState>>, value: &Value) -> mlua::Result<bool> {
    match value {
        Value::Nil => Ok(true),
        Value::UserData(userdata) if userdata.is::<InstanceData>() => {
            let data = userdata.borrow::<InstanceData>()?;
            if data.instance.class_name() != "DataStoreGetOptions" {
                return Err(mlua::Error::RuntimeError(
                    "invalid argument #2 to 'GetAsync' (DataStoreGetOptions expected)".to_owned(),
                ));
            }
            let _ = host;
            Ok(instance_bool(&data.instance, "UseCache", true))
        }
        _ => Err(mlua::Error::RuntimeError(
            "invalid argument #2 to 'GetAsync' (DataStoreGetOptions expected)".to_owned(),
        )),
    }
}

/// Reads user metadata stored on an options instance.
fn options_metadata(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    allowed: &[&str],
    method: &str,
) -> mlua::Result<ServiceTable> {
    match value {
        Value::Nil => Ok(ServiceTable::new()),
        Value::UserData(userdata) if userdata.is::<InstanceData>() => {
            let data = userdata.borrow::<InstanceData>()?;
            let class = data.instance.class_name();
            if !allowed.contains(&class) {
                return Err(mlua::Error::RuntimeError(format!(
                    "invalid argument to '{method}' ({class} is not an options object)"
                )));
            }
            Ok(host
                .borrow()
                .service_host
                .option_metadata
                .get(&data.instance.referent())
                .cloned()
                .unwrap_or_default())
        }
        _ => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{method}' (options expected)"
        ))),
    }
}

/// The identity of the data store a method was called on.
fn store_identity_call(
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
) -> mlua::Result<StoreIdentity> {
    let data = this.borrow::<InstanceData>()?;
    store_identity(host, &data.instance)
}

/// The unpacked values of an optional read result.
fn read_values(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    value: Option<(ServiceValue, Option<KeyInfo>)>,
) -> mlua::Result<Vec<Value>> {
    match value {
        None => Ok(vec![Value::Nil, Value::Nil]),
        Some((value, info)) => {
            let value = services::service_to_lua(lua, &value)?;
            let info = match info {
                Some(info) => services::key_info_value(lua, host, &info)?,
                None => Value::Nil,
            };
            Ok(vec![value, info])
        }
    }
}

/// The unpacked values of an update outcome.
fn update_values(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    outcome: ServiceUpdateOutcome,
) -> mlua::Result<Vec<Value>> {
    Ok(match outcome {
        ServiceUpdateOutcome::Written { value, info } => {
            let value = services::service_to_lua(lua, &value)?;
            let info = match info {
                Some(info) => services::key_info_value(lua, host, &info)?,
                None => Value::Nil,
            };
            vec![value, info]
        }
        ServiceUpdateOutcome::Cancelled { info } => {
            let info = match info {
                Some(info) => services::key_info_value(lua, host, &info)?,
                None => Value::Nil,
            };
            vec![Value::Nil, info]
        }
    })
}

fn begin_get(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    (key, options): (Value, Value),
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let key = arg_utf8("GetAsync", 1, &key)?;
    let use_cache = use_cache_option(host, &options)?;
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let (ordered, name, scope, all_scopes) = split_identity(&identity);
    let result = provider
        .get(
            ordered,
            &name,
            &scope,
            all_scopes,
            &key,
            use_cache,
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(value) => services::pack_read(lua, value, host),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::Get {
                    ordered,
                    name,
                    scope,
                    all_scopes,
                    key,
                    use_cache,
                },
            );
            Ok(Value::Nil)
        }
    }
}

/// Splits a data-store identity into provider arguments.
fn split_identity(identity: &StoreIdentity) -> (bool, String, String, bool) {
    match identity {
        StoreIdentity::Standard {
            name,
            scope,
            all_scopes,
        } => (false, name.clone(), scope.clone(), *all_scopes),
        StoreIdentity::Ordered { name, scope } => (true, name.clone(), scope.clone(), false),
    }
}

fn begin_set(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    (key, value, user_ids, options): (Value, Value, Value, Value),
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let key = arg_utf8("SetAsync", 1, &key)?;
    let provider = datastore(host)?;
    let value = services::lua_to_service(host, &value)?;
    let ids = arg_user_ids(&provider, "SetAsync", 3, &user_ids)?;
    let metadata = options_metadata(host, &options, &["DataStoreSetOptions"], "SetAsync")?;
    let now = now_ms(host)?;
    let (ordered, name, scope, all_scopes) = split_identity(&identity);
    let result = provider
        .set(
            ordered,
            &name,
            &scope,
            all_scopes,
            &key,
            &value,
            &ids,
            &metadata,
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(version) => match version {
            Some(version) => services::pack(lua, [Value::String(lua.create_string(&version)?)]),
            None => services::pack(lua, [Value::Nil]),
        },
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::Set {
                    ordered,
                    name,
                    scope,
                    all_scopes,
                    key,
                    value,
                    user_ids: ids,
                    metadata,
                },
            );
            Ok(Value::Nil)
        }
    }
}

fn begin_increment(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    (key, delta, user_ids, options): (Value, Value, Value, Value),
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let key = arg_utf8("IncrementAsync", 1, &key)?;
    let delta = match delta {
        Value::Nil => 1.0,
        other => arg_number("IncrementAsync", 2, &other)?,
    };
    let provider = datastore(host)?;
    let ids = arg_user_ids(&provider, "IncrementAsync", 3, &user_ids)?;
    let metadata = options_metadata(
        host,
        &options,
        &["DataStoreIncrementOptions", "DataStoreSetOptions"],
        "IncrementAsync",
    )?;
    let now = now_ms(host)?;
    let (ordered, name, scope, all_scopes) = split_identity(&identity);
    let result = provider
        .increment(
            ordered,
            &name,
            &scope,
            all_scopes,
            &key,
            delta,
            &ids,
            &metadata,
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(value) => services::pack(lua, [Value::Number(value)]),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::Increment {
                    ordered,
                    name,
                    scope,
                    all_scopes,
                    key,
                    delta,
                    user_ids: ids,
                    metadata,
                },
            );
            Ok(Value::Nil)
        }
    }
}

/// `GlobalDataStore:OnUpdate(key, callback)`.
///
/// The callback fires when another server writes the key. The local backend
/// runs exactly one server, so the registration is stored and can be
/// disconnected, but no remote write exists to observe. The reference
/// documents the method as deprecated.
fn begin_on_update(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    args: mlua::MultiValue,
) -> mlua::Result<Value> {
    let (this, values) = split_self(args)?;
    let identity = store_identity_call(host, &this)?;
    let key = arg_utf8("OnUpdate", 1, &at(&values, 0))?;
    if key.is_empty() || key.len() > 50 {
        return Err(mlua::Error::RuntimeError(
            "OnUpdate: key must be between 1 and 50 characters".to_owned(),
        ));
    }
    let callback = match at(&values, 1) {
        Value::Function(callback) => callback,
        other => return Err(type_error("OnUpdate", 2, "function", &other)),
    };
    let (ordered, name, scope, _) = split_identity(&identity);
    let _store = format!(
        "{}:{name}:{scope}",
        if ordered { "ordered" } else { "standard" }
    );
    let _callback = callback;
    let _key = key;
    let id = {
        let mut state = host.borrow_mut();
        let id = state.engine.next_datastore_update;
        state.engine.next_datastore_update += 1;
        state.engine.datastore_updates.push(id);
        id
    };
    let connection = lua.create_table()?;
    connection.set("Connected", true)?;
    let disconnect_host = Rc::clone(host);
    let disconnect = lua.create_function(move |_, _: Value| {
        disconnect_host
            .borrow_mut()
            .engine
            .datastore_updates
            .retain(|existing| *existing != id);
        Ok(())
    })?;
    connection.set("Disconnect", disconnect.clone())?;
    connection.set("disconnect", disconnect)?;
    Ok(Value::Table(connection))
}

fn begin_remove(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    key: Value,
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let key = arg_utf8("RemoveAsync", 1, &key)?;
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let (ordered, name, scope, all_scopes) = split_identity(&identity);
    let result = provider
        .remove(
            ordered,
            &name,
            &scope,
            all_scopes,
            &key,
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(value) => services::pack_read(lua, value, host),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::Remove {
                    ordered,
                    name,
                    scope,
                    all_scopes,
                    key,
                },
            );
            Ok(Value::Nil)
        }
    }
}

/// The script-visible text of an error, without a traceback or the wrapper's
/// `runtime error:` marker.
fn error_text(error: &mlua::Error) -> String {
    let text = callback_message(error);
    let text = text.strip_prefix("runtime error: ").unwrap_or(&text);
    text.split("\nstack traceback:")
        .next()
        .unwrap_or(text)
        .to_owned()
}

/// The script message carried by a callback failure.
fn callback_message(error: &mlua::Error) -> String {
    match error {
        mlua::Error::CallbackError { cause, .. } | mlua::Error::WithContext { cause, .. } => {
            callback_message(cause)
        }
        other => other.to_string(),
    }
}

/// Whether a callback error means the callback yielded.
fn is_yield_error(error: &mlua::Error) -> bool {
    callback_message(error)
        .to_ascii_lowercase()
        .contains("yield")
}

/// Removes the `source:line:` prefix Luau adds to `error` messages.
fn strip_error_location(text: &str) -> String {
    if let Some((head, tail)) = text.rsplit_once(": ")
        && let Some((_, line)) = head.rsplit_once(':')
        && line.chars().all(|character| character.is_ascii_digit())
        && (head.starts_with('[') || head.contains('.'))
    {
        return tail.to_owned();
    }
    text.to_owned()
}

/// Converts the callback's return values into an update decision.
fn update_decision(
    host: &Rc<RefCell<HostState>>,
    returns: mlua::MultiValue,
) -> Result<ServiceUpdateDecision, ServiceError> {
    let values: Vec<Value> = returns.into_iter().collect();
    let value = values.first().cloned().unwrap_or(Value::Nil);
    if matches!(value, Value::Nil) {
        return Ok(ServiceUpdateDecision::Cancel);
    }
    let value = services::lua_to_service(host, &value)
        .map_err(|error| ServiceError::new(callback_message(&error)))?;
    let mut user_ids = Vec::new();
    if let Some(Value::Table(table)) = values.get(1) {
        for item in table.clone().sequence_values::<Value>() {
            let Ok(item) = item else {
                return Err(ServiceError::new(
                    "513: Attribute userId format is invalid.",
                ));
            };
            let number = match item {
                Value::Integer(number) => number as f64,
                Value::Number(number) => number,
                _ => {
                    return Err(ServiceError::new(
                        "513: Attribute userId format is invalid.",
                    ));
                }
            };
            if !number.is_finite() || number.fract() != 0.0 || number < 0.0 {
                return Err(ServiceError::new(
                    "513: Attribute userId format is invalid.",
                ));
            }
            user_ids.push(number as u64);
        }
    } else if let Some(other) = values.get(1)
        && !matches!(other, Value::Nil)
    {
        return Err(ServiceError::new(
            "513: Attribute userId format is invalid.",
        ));
    }
    let metadata = match values.get(2) {
        None | Some(Value::Nil) => ServiceTable::new(),
        Some(Value::Table(table)) => table_to_service_table(host, table)
            .map_err(|error| ServiceError::new(callback_message(&error)))?,
        Some(_) => {
            return Err(ServiceError::new(
                "513: Attribute metadata format is invalid.",
            ));
        }
    };
    Ok(ServiceUpdateDecision::Write {
        value,
        user_ids,
        metadata,
    })
}

fn begin_update(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    (key, callback): (Value, Value),
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let key = arg_utf8("UpdateAsync", 1, &key)?;
    let callback = match callback {
        Value::Function(callback) => callback,
        other => return Err(type_error("UpdateAsync", 2, "function", &other)),
    };
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let (ordered, name, scope, all_scopes) = split_identity(&identity);
    let lua_clone = lua.clone();
    let host_clone = Rc::clone(host);
    let mut transform = |value: Option<&ServiceValue>,
                         info: Option<&KeyInfo>|
     -> Result<ServiceUpdateDecision, ServiceError> {
        let value = match value {
            Some(value) => services::service_to_lua(&lua_clone, value)
                .map_err(|error| ServiceError::new(callback_message(&error)))?,
            None => Value::Nil,
        };
        let info = match info {
            Some(info) => services::key_info_value(&lua_clone, &host_clone, info)
                .map_err(|error| ServiceError::new(callback_message(&error)))?,
            None => Value::Nil,
        };
        let returns = callback
            .call::<mlua::MultiValue>((value, info))
            .map_err(|error| {
                if is_yield_error(&error) {
                    ServiceError::new("104: UpdateAsync callback cannot yield.")
                } else {
                    ServiceError::new(strip_error_location(&error_text(&error)))
                }
            })?;
        update_decision(&host_clone, returns)
    };
    let result = provider
        .update(
            ordered,
            &name,
            &scope,
            all_scopes,
            &key,
            &mut transform,
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(outcome) => update_outcome_value(lua, host, outcome),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::Update {
                    ordered,
                    name,
                    scope,
                    all_scopes,
                    key,
                    callback,
                },
            );
            Ok(Value::Nil)
        }
    }
}

/// Packs an update outcome as `(value, keyInfo)`.
fn update_outcome_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    outcome: ServiceUpdateOutcome,
) -> mlua::Result<Value> {
    match outcome {
        ServiceUpdateOutcome::Written { value, info } => {
            let value = services::service_to_lua(lua, &value)?;
            let info = match info {
                Some(info) => services::key_info_value(lua, host, &info)?,
                None => Value::Nil,
            };
            services::pack(lua, [value, info])
        }
        ServiceUpdateOutcome::Cancelled { info } => {
            let info = match info {
                Some(info) => services::key_info_value(lua, host, &info)?,
                None => Value::Nil,
            };
            services::pack(lua, [Value::Nil, info])
        }
    }
}

fn begin_get_version(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    (key, version): (Value, Value),
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let key = arg_utf8("GetVersionAsync", 1, &key)?;
    let version = arg_utf8("GetVersionAsync", 2, &version)?;
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let (_, name, scope, all_scopes) = split_identity(&identity);
    let result = provider
        .get_version(
            &name,
            &scope,
            all_scopes,
            &key,
            &version,
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(value) => services::pack_read(lua, value, host),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::GetVersion {
                    name,
                    scope,
                    all_scopes,
                    key,
                    version,
                },
            );
            Ok(Value::Nil)
        }
    }
}

fn begin_get_version_at_time(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    (key, timestamp): (Value, Value),
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let key = arg_utf8("GetVersionAtTimeAsync", 1, &key)?;
    let timestamp = arg_integer("GetVersionAtTimeAsync", 2, &timestamp)?;
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let (_, name, scope, all_scopes) = split_identity(&identity);
    let result = provider
        .get_version_at_time(
            &name,
            &scope,
            all_scopes,
            &key,
            timestamp,
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(value) => services::pack_read(lua, value, host),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::GetVersionAtTime {
                    name,
                    scope,
                    all_scopes,
                    key,
                    timestamp,
                },
            );
            Ok(Value::Nil)
        }
    }
}

fn begin_remove_version(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    (key, version): (Value, Value),
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let key = arg_utf8("RemoveVersionAsync", 1, &key)?;
    let version = arg_utf8("RemoveVersionAsync", 2, &version)?;
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let (_, name, scope, all_scopes) = split_identity(&identity);
    let result = provider
        .remove_version(
            &name,
            &scope,
            all_scopes,
            &key,
            &version,
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(()) => services::pack(lua, std::iter::empty()),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::RemoveVersion {
                    name,
                    scope,
                    all_scopes,
                    key,
                    version,
                },
            );
            Ok(Value::Nil)
        }
    }
}

fn begin_list_keys(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    (prefix, page_size, cursor, exclude_deleted): (Value, Value, Value, Value),
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let prefix = arg_optional_string("ListKeysAsync", 1, &prefix, "")?;
    let page_size = arg_optional_integer("ListKeysAsync", 2, &page_size)?.unwrap_or(0);
    let cursor = match &cursor {
        Value::Nil => None,
        other => Some(arg_utf8("ListKeysAsync", 3, other)?),
    };
    let exclude_deleted = arg_bool_default("ListKeysAsync", 4, &exclude_deleted, false)?;
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let (_, name, scope, all_scopes) = split_identity(&identity);
    let result = provider
        .list_keys(
            &name,
            &scope,
            all_scopes,
            &prefix,
            u32::try_from(page_size).unwrap_or(0),
            cursor.as_deref(),
            exclude_deleted,
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(pages) => page_pack(lua, host, "DataStoreKeyPages", &pages),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::ListKeys {
                    name,
                    scope,
                    all_scopes,
                    prefix,
                    page_size: u32::try_from(page_size).unwrap_or(0),
                    cursor,
                    exclude_deleted,
                },
            );
            Ok(Value::Nil)
        }
    }
}

fn begin_list_versions(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    (key, direction, min_date, max_date, page_size): (Value, Value, Value, Value, Value),
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let key = arg_utf8("ListVersionsAsync", 1, &key)?;
    let ascending = enum_direction(host, &direction, "ListVersionsAsync")?;
    let min_date = arg_optional_integer("ListVersionsAsync", 3, &min_date)?;
    let max_date = arg_optional_integer("ListVersionsAsync", 4, &max_date)?;
    let page_size = arg_optional_integer("ListVersionsAsync", 5, &page_size)?.unwrap_or(0);
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let (_, name, scope, all_scopes) = split_identity(&identity);
    let result = provider
        .list_versions(
            &name,
            &scope,
            all_scopes,
            &key,
            ascending,
            min_date,
            max_date,
            u32::try_from(page_size).unwrap_or(0),
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(pages) => page_pack(lua, host, "DataStoreVersionPages", &pages),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::ListVersions {
                    name,
                    scope,
                    all_scopes,
                    key,
                    ascending,
                    min_date,
                    max_date,
                    page_size: u32::try_from(page_size).unwrap_or(0),
                },
            );
            Ok(Value::Nil)
        }
    }
}

/// Reads a `SortDirection` enum argument; nil and absent mean ascending.
fn enum_direction(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    method: &str,
) -> mlua::Result<bool> {
    if matches!(value, Value::Nil) {
        return Ok(true);
    }
    let Value::UserData(userdata) = value else {
        return Err(type_error(method, 2, "Enum.SortDirection", value));
    };
    let item = userdata.borrow::<crate::enum_api::EnumItemData>()?;
    if item.enum_name != "SortDirection" {
        return Err(type_error(method, 2, "Enum.SortDirection", value));
    }
    let _ = host;
    match item.item_name.as_str() {
        "Ascending" => Ok(true),
        "Descending" => Ok(false),
        _ => Err(type_error(method, 2, "Enum.SortDirection", value)),
    }
}

fn begin_list_stores(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    (prefix, page_size, cursor): (Value, Value, Value),
) -> mlua::Result<Value> {
    let prefix = arg_optional_string("ListDataStoresAsync", 1, &prefix, "")?;
    let page_size = arg_optional_integer("ListDataStoresAsync", 2, &page_size)?.unwrap_or(0);
    let cursor = match &cursor {
        Value::Nil => None,
        other => Some(arg_utf8("ListDataStoresAsync", 3, other)?),
    };
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let result = provider
        .list_stores(
            &prefix,
            u32::try_from(page_size).unwrap_or(0),
            cursor.as_deref(),
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(pages) => page_pack(lua, host, "DataStoreListingPages", &pages),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::ListStores {
                    prefix,
                    page_size: u32::try_from(page_size).unwrap_or(0),
                    cursor,
                },
            );
            Ok(Value::Nil)
        }
    }
}

fn begin_get_sorted(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    (ascending, page_size, min_value, max_value): (Value, Value, Value, Value),
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    let ascending = arg_bool_default("GetSortedAsync", 1, &ascending, true)?;
    let page_size = arg_optional_integer("GetSortedAsync", 2, &page_size)?.unwrap_or(0);
    let min_value = optional_number("GetSortedAsync", &min_value)?;
    let max_value = optional_number("GetSortedAsync", &max_value)?;
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let (_, name, scope, _) = split_identity(&identity);
    let result = provider
        .get_sorted(
            &name,
            &scope,
            ascending,
            u32::try_from(page_size).unwrap_or(0),
            min_value,
            max_value,
            ServiceCharge::Automatic,
            now,
        )
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(pages) => page_pack(lua, host, "DataStorePages", &pages),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::GetSorted {
                    name,
                    scope,
                    ascending,
                    page_size: u32::try_from(page_size).unwrap_or(0),
                    min_value,
                    max_value,
                },
            );
            Ok(Value::Nil)
        }
    }
}

/// Reads an optional numeric value without integrality checks.
fn optional_number(method: &str, value: &Value) -> mlua::Result<Option<f64>> {
    match value {
        Value::Nil => Ok(None),
        other => Ok(Some(arg_number(method, 3, other)?)),
    }
}

fn begin_batch_get(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    keys: Value,
) -> mlua::Result<Value> {
    let identity = store_identity_call(host, this)?;
    // The reference documents this method as ordered-store only; a standard
    // store raises instead of returning partial data.
    if !split_identity(&identity).0 {
        return Err(runtime_error(ServiceError::new(
            "BatchGetAsync is only supported on OrderedDataStore.",
        )));
    }
    let Value::Table(table) = keys else {
        return Err(type_error("BatchGetAsync", 1, "table", &keys));
    };
    let mut names = Vec::new();
    for item in table.clone().sequence_values::<Value>() {
        let item = item?;
        names.push(arg_utf8("BatchGetAsync", 1, &item)?);
    }
    let provider = datastore(host)?;
    let now = now_ms(host)?;
    let (_, name, scope, _) = split_identity(&identity);
    let result = provider
        .batch_get(&name, &scope, &names, ServiceCharge::Automatic, now)
        .map_err(runtime_error)?;
    match result {
        ServiceCallResult::Ready(table) => services::pack(
            lua,
            [services::service_to_lua(lua, &ServiceValue::Table(table))?],
        ),
        ServiceCallResult::Queued(ticket) => {
            let thread = current_thread(host)?;
            park_queued(
                host,
                thread,
                ticket,
                Retry::BatchGet {
                    name,
                    scope,
                    keys: names,
                },
            );
            Ok(Value::Nil)
        }
    }
}

/// Splits the `self` userdata from the remaining arguments.
fn split_self(args: mlua::MultiValue) -> mlua::Result<(AnyUserData, Vec<Value>)> {
    let mut values: Vec<Value> = args.into_iter().collect();
    if values.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "missing self argument".to_owned(),
        ));
    }
    let Value::UserData(this) = values.remove(0) else {
        return Err(mlua::Error::RuntimeError(
            "missing self argument".to_owned(),
        ));
    };
    Ok((this, values))
}

fn at(values: &[Value], index: usize) -> Value {
    values.get(index).cloned().unwrap_or(Value::Nil)
}

fn begin_get_data_store(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    args: Vec<Value>,
) -> mlua::Result<Value> {
    let name = arg_utf8("GetDataStore", 1, &at(&args, 0))?;
    let scope = arg_optional_string("GetDataStore", 2, &at(&args, 1), "global")?;
    let mut all_scopes = false;
    if let Value::UserData(userdata) = at(&args, 2) {
        let data = userdata.borrow::<InstanceData>()?;
        if data.instance.class_name() == "DataStoreOptions" {
            all_scopes = instance_bool(&data.instance, "AllScopes", false);
        } else if !matches!(at(&args, 2), Value::Nil) {
            return Err(mlua::Error::RuntimeError(
                "invalid argument #3 to 'GetDataStore' (DataStoreOptions expected)".to_owned(),
            ));
        }
    } else if !matches!(at(&args, 2), Value::Nil) {
        return Err(mlua::Error::RuntimeError(
            "invalid argument #3 to 'GetDataStore' (DataStoreOptions expected)".to_owned(),
        ));
    }
    let provider = datastore(host)?;
    provider
        .open_store(&name, &scope, all_scopes)
        .map_err(runtime_error)?;
    let map_key = (name.clone(), scope.clone(), all_scopes);
    store_object(
        lua,
        host,
        "DataStore",
        StoreIdentity::Standard {
            name,
            scope,
            all_scopes,
        },
        map_key,
    )
}

fn begin_get_ordered_store(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    args: Vec<Value>,
) -> mlua::Result<Value> {
    let name = arg_utf8("GetOrderedDataStore", 1, &at(&args, 0))?;
    let scope = arg_optional_string("GetOrderedDataStore", 2, &at(&args, 1), "global")?;
    datastore(host)?
        .open_ordered_store(&name, &scope)
        .map_err(runtime_error)?;
    ordered_store_object(lua, host, &name, &scope)
}

fn begin_get_global_store(lua: &Lua, host: &Rc<RefCell<HostState>>) -> mlua::Result<Value> {
    datastore(host)?
        .open_store("Global", "u", false)
        .map_err(runtime_error)?;
    store_object(
        lua,
        host,
        "DataStore",
        StoreIdentity::Standard {
            name: "Global".to_owned(),
            scope: "u".to_owned(),
            all_scopes: false,
        },
        ("\u{0}global".to_owned(), String::new(), false),
    )
}

/// Reads an enum item name.
fn enum_item_name(value: &Value, expected: &str, method: &str) -> mlua::Result<String> {
    let Value::UserData(userdata) = value else {
        return Err(type_error(method, 1, expected, value));
    };
    let item = userdata.borrow::<crate::enum_api::EnumItemData>()?;
    if item.enum_name != expected {
        return Err(type_error(method, 1, expected, value));
    }
    Ok(item.item_name.clone())
}

fn begin_request_budget(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    args: Vec<Value>,
) -> mlua::Result<Value> {
    let name = enum_item_name(
        &at(&args, 0),
        "DataStoreRequestType",
        "GetRequestBudgetForRequestType",
    )?;
    let now = now_ms(host)?;
    let budget = datastore(host)?
        .request_budget(&name, false, now)
        .ok_or_else(|| {
            mlua::Error::RuntimeError(format!(
                "GetRequestBudgetForRequestType: unknown request type {name}."
            ))
        })?;
    services::pack(lua, [Value::Number(budget as f64)])
}

fn begin_set_rate_limit(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    args: Vec<Value>,
) -> mlua::Result<Value> {
    let name = enum_item_name(
        &at(&args, 0),
        "DataStoreRequestType",
        "SetRateLimitForRequestType",
    )?;
    let base = arg_number("SetRateLimitForRequestType", 2, &at(&args, 1))?;
    let per_player = arg_number("SetRateLimitForRequestType", 3, &at(&args, 2))?;
    if !base.is_finite() || base.fract() != 0.0 || base < 0.0 {
        return Err(runtime_error(ServiceError::new(
            "SetRateLimitForRequestType: value is out of range.",
        )));
    }
    if !per_player.is_finite() || per_player.fract() != 0.0 || per_player < 0.0 {
        return Err(runtime_error(ServiceError::new(
            "SetRateLimitForRequestType: value is out of range.",
        )));
    }
    let now = now_ms(host)?;
    datastore(host)?
        .set_rate_limit(&name, base as u64, per_player as u64, now)
        .map_err(runtime_error)?;
    services::pack(lua, std::iter::empty())
}

fn begin_get_current_page(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let Some(state) = page_state(host, &data.instance) else {
        return services::pack(lua, [Value::Nil]);
    };
    services::pack(lua, [values_table(lua, state.current())?])
}

fn begin_advance_page(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let referent = data.instance.referent();
    let mut state_host = host.borrow_mut();
    let Some(state) = state_host.service_host.pages.get_mut(&referent) else {
        return Err(mlua::Error::RuntimeError("invalid page object".to_owned()));
    };
    state.advance().map_err(runtime_error)?;
    services::pack(lua, std::iter::empty())
}

/// Builds one wrapped method from a begin function.
fn wrapped<F>(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    wait: &Function,
    begin: F,
) -> mlua::Result<Function>
where
    F: Fn(&Lua, &Rc<RefCell<HostState>>, mlua::MultiValue) -> mlua::Result<Value> + 'static,
{
    let host = Rc::clone(host);
    let function =
        lua.create_function(
            move |lua, args: mlua::MultiValue| match begin(lua, &host, args) {
                Ok(value) => Ok(value),
                Err(error) => {
                    let text = error_text(&error);
                    services::pack_error(lua, &ServiceError::new(text))
                }
            },
        )?;
    wrap(lua, wait, function)
}

/// Adapts a self-taking begin function to a multi-argument begin function.
fn self_begin<F>(
    begin: F,
) -> impl Fn(&Lua, &Rc<RefCell<HostState>>, mlua::MultiValue) -> mlua::Result<Value>
where
    F: Fn(&Lua, &Rc<RefCell<HostState>>, &AnyUserData, Vec<Value>) -> mlua::Result<Value>,
{
    move |lua, host, args| {
        let (this, values) = split_self(args)?;
        begin(lua, host, &this, values)
    }
}

/// Installs every service method and the shared wrapper factory.
pub(crate) fn install(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let wait = host
        .borrow()
        .functions
        .service_wait
        .clone()
        .ok_or_else(|| ScriptError::Lua("the service wait helper is missing".to_owned()))?;
    let mut methods: Vec<((String, String), Function)> = Vec::new();

    for class in ["DataStore", "OrderedDataStore", "GlobalDataStore"] {
        let functions = [
            (
                "GetAsync",
                wrapped(
                    lua,
                    host,
                    &wait,
                    self_begin(|lua, host, this, values| {
                        begin_get(lua, host, this, (at(&values, 0), at(&values, 1)))
                    }),
                )?,
            ),
            (
                "SetAsync",
                wrapped(
                    lua,
                    host,
                    &wait,
                    self_begin(|lua, host, this, values| {
                        begin_set(
                            lua,
                            host,
                            this,
                            (
                                at(&values, 0),
                                at(&values, 1),
                                at(&values, 2),
                                at(&values, 3),
                            ),
                        )
                    }),
                )?,
            ),
            (
                "IncrementAsync",
                wrapped(
                    lua,
                    host,
                    &wait,
                    self_begin(|lua, host, this, values| {
                        begin_increment(
                            lua,
                            host,
                            this,
                            (
                                at(&values, 0),
                                at(&values, 1),
                                at(&values, 2),
                                at(&values, 3),
                            ),
                        )
                    }),
                )?,
            ),
            (
                "UpdateAsync",
                wrapped(
                    lua,
                    host,
                    &wait,
                    self_begin(|lua, host, this, values| {
                        begin_update(lua, host, this, (at(&values, 0), at(&values, 1)))
                    }),
                )?,
            ),
            (
                "RemoveAsync",
                wrapped(
                    lua,
                    host,
                    &wait,
                    self_begin(|lua, host, this, values| {
                        begin_remove(lua, host, this, at(&values, 0))
                    }),
                )?,
            ),
        ];
        for (name, function) in functions {
            methods.push(((class.to_owned(), name.to_owned()), function));
        }
    }

    let data_store_only = [
        (
            "GetVersionAsync",
            wrapped(
                lua,
                host,
                &wait,
                self_begin(|lua, host, this, values| {
                    begin_get_version(lua, host, this, (at(&values, 0), at(&values, 1)))
                }),
            )?,
        ),
        (
            "GetVersionAtTimeAsync",
            wrapped(
                lua,
                host,
                &wait,
                self_begin(|lua, host, this, values| {
                    begin_get_version_at_time(lua, host, this, (at(&values, 0), at(&values, 1)))
                }),
            )?,
        ),
        (
            "RemoveVersionAsync",
            wrapped(
                lua,
                host,
                &wait,
                self_begin(|lua, host, this, values| {
                    begin_remove_version(lua, host, this, (at(&values, 0), at(&values, 1)))
                }),
            )?,
        ),
        (
            "ListKeysAsync",
            wrapped(
                lua,
                host,
                &wait,
                self_begin(|lua, host, this, values| {
                    begin_list_keys(
                        lua,
                        host,
                        this,
                        (
                            at(&values, 0),
                            at(&values, 1),
                            at(&values, 2),
                            at(&values, 3),
                        ),
                    )
                }),
            )?,
        ),
        (
            "ListVersionsAsync",
            wrapped(
                lua,
                host,
                &wait,
                self_begin(|lua, host, this, values| {
                    begin_list_versions(
                        lua,
                        host,
                        this,
                        (
                            at(&values, 0),
                            at(&values, 1),
                            at(&values, 2),
                            at(&values, 3),
                            at(&values, 4),
                        ),
                    )
                }),
            )?,
        ),
    ];
    for (name, function) in data_store_only {
        methods.push((("DataStore".to_owned(), name.to_owned()), function));
    }

    let ordered_only = [
        (
            "GetSortedAsync",
            wrapped(
                lua,
                host,
                &wait,
                self_begin(|lua, host, this, values| {
                    begin_get_sorted(
                        lua,
                        host,
                        this,
                        (
                            at(&values, 0),
                            at(&values, 1),
                            at(&values, 2),
                            at(&values, 3),
                        ),
                    )
                }),
            )?,
        ),
        (
            "BatchGetAsync",
            wrapped(
                lua,
                host,
                &wait,
                self_begin(|lua, host, this, values| {
                    begin_batch_get(lua, host, this, at(&values, 0))
                }),
            )?,
        ),
    ];
    for (name, function) in ordered_only {
        methods.push((("OrderedDataStore".to_owned(), name.to_owned()), function));
    }

    // `BatchGetAsync` is declared on `DataStore`, `OrderedDataStore` and
    // `GlobalDataStore`; every store resolves keys through the same backend.
    for class in ["DataStore", "GlobalDataStore"] {
        let function = wrapped(
            lua,
            host,
            &wait,
            self_begin(|lua, host, this, values| begin_batch_get(lua, host, this, at(&values, 0))),
        )?;
        methods.push(((class.to_owned(), "BatchGetAsync".to_owned()), function));
    }

    // The deprecated `OnUpdate` callback fires when another server writes a
    // key. The local backend runs one server, so a registration is recorded
    // and its connection can be disconnected, but no remote write occurs.
    for class in ["DataStore", "OrderedDataStore", "GlobalDataStore"] {
        let host = Rc::clone(host);
        let function = lua.create_function(move |lua, args: mlua::MultiValue| {
            begin_on_update(lua, &host, args)
        })?;
        methods.push(((class.to_owned(), "OnUpdate".to_owned()), function));
    }

    let service_methods = [
        (
            "GetDataStore",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_get_data_store(lua, host, values)
            })?,
        ),
        (
            "GetOrderedDataStore",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_get_ordered_store(lua, host, values)
            })?,
        ),
        (
            "GetGlobalDataStore",
            wrapped(lua, host, &wait, |lua, host, _args| {
                begin_get_global_store(lua, host)
            })?,
        ),
        (
            "ListDataStoresAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_list_stores(lua, host, (at(&values, 0), at(&values, 1), at(&values, 2)))
            })?,
        ),
        (
            "GetRequestBudgetForRequestType",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_request_budget(lua, host, values)
            })?,
        ),
        (
            "SetRateLimitForRequestType",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_set_rate_limit(lua, host, values)
            })?,
        ),
    ];
    for (name, function) in service_methods {
        methods.push((("DataStoreService".to_owned(), name.to_owned()), function));
    }

    let page_methods = [
        (
            "GetCurrentPage",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (this, _) = split_self(args)?;
                begin_get_current_page(lua, host, &this)
            })?,
        ),
        (
            "AdvanceToNextPageAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (this, _) = split_self(args)?;
                begin_advance_page(lua, host, &this)
            })?,
        ),
    ];
    for class in [
        "DataStorePages",
        "DataStoreKeyPages",
        "DataStoreListingPages",
        "DataStoreVersionPages",
        "MemoryStoreHashMapPages",
        "Pages",
    ] {
        for (name, function) in &page_methods {
            methods.push(((class.to_owned(), name.to_string()), function.clone()));
        }
    }

    let memory_service = [
        (
            "GetQueue",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_get_queue(lua, host, values)
            })?,
        ),
        (
            "GetSortedMap",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_get_sorted_map(lua, host, values)
            })?,
        ),
        (
            "GetHashMap",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_get_hash_map(lua, host, values)
            })?,
        ),
    ];
    for (name, function) in memory_service {
        methods.push((("MemoryStoreService".to_owned(), name.to_owned()), function));
    }

    let queue_methods = [
        (
            "AddAsync",
            wrapped(lua, host, &wait, self_begin(begin_queue_add))?,
        ),
        (
            "ReadAsync",
            wrapped(lua, host, &wait, self_begin(begin_queue_read))?,
        ),
        (
            "RemoveAsync",
            wrapped(lua, host, &wait, self_begin(begin_queue_remove))?,
        ),
        (
            "GetSizeAsync",
            wrapped(lua, host, &wait, self_begin(begin_queue_size))?,
        ),
    ];
    for (name, function) in queue_methods {
        methods.push((("MemoryStoreQueue".to_owned(), name.to_owned()), function));
    }

    let sorted_methods = [
        (
            "SetAsync",
            wrapped(lua, host, &wait, self_begin(begin_sorted_set))?,
        ),
        (
            "GetAsync",
            wrapped(lua, host, &wait, self_begin(begin_sorted_get))?,
        ),
        (
            "GetRangeAsync",
            wrapped(lua, host, &wait, self_begin(begin_sorted_range))?,
        ),
        (
            "UpdateAsync",
            wrapped(lua, host, &wait, self_begin(begin_sorted_update))?,
        ),
        (
            "RemoveAsync",
            wrapped(lua, host, &wait, self_begin(begin_sorted_remove))?,
        ),
        (
            "GetSizeAsync",
            wrapped(lua, host, &wait, self_begin(begin_sorted_size))?,
        ),
    ];
    for (name, function) in sorted_methods {
        methods.push((
            ("MemoryStoreSortedMap".to_owned(), name.to_owned()),
            function,
        ));
    }

    let hash_methods = [
        (
            "SetAsync",
            wrapped(lua, host, &wait, self_begin(begin_hash_set))?,
        ),
        (
            "GetAsync",
            wrapped(lua, host, &wait, self_begin(begin_hash_get))?,
        ),
        (
            "UpdateAsync",
            wrapped(lua, host, &wait, self_begin(begin_hash_update))?,
        ),
        (
            "RemoveAsync",
            wrapped(lua, host, &wait, self_begin(begin_hash_remove))?,
        ),
        (
            "ListItemsAsync",
            wrapped(lua, host, &wait, self_begin(begin_hash_list))?,
        ),
    ];
    for (name, function) in hash_methods {
        methods.push((("MemoryStoreHashMap".to_owned(), name.to_owned()), function));
    }

    let messaging_methods = [
        (
            "PublishAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_publish(lua, host, values)
            })?,
        ),
        (
            "SubscribeAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_subscribe(lua, host, values)
            })?,
        ),
    ];
    for (name, function) in messaging_methods {
        methods.push((("MessagingService".to_owned(), name.to_owned()), function));
    }

    let http_methods = [
        (
            "JSONEncode",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_json_encode(lua, host, values)
            })?,
        ),
        (
            "JSONDecode",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_json_decode(lua, host, values)
            })?,
        ),
        (
            "GenerateGUID",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_generate_guid(lua, host, values)
            })?,
        ),
        (
            "UrlEncode",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_url_encode(lua, host, values)
            })?,
        ),
        (
            "RequestAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_request_async(lua, host, values)
            })?,
        ),
        (
            "GetAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_get_async(lua, host, values)
            })?,
        ),
        (
            "PostAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_post_async(lua, host, values)
            })?,
        ),
    ];
    for (name, function) in http_methods {
        methods.push((("HttpService".to_owned(), name.to_owned()), function));
    }
    methods.push((
        ("HttpService".to_owned(), "RequestInternal".to_owned()),
        wrapped(lua, host, &wait, |lua, host, args| {
            let (_, values) = split_self(args)?;
            begin_request_internal(lua, host, values)
        })?,
    ));

    for (name, function) in session_methods(lua)? {
        methods.push((("SessionService".to_owned(), name), function));
    }

    let teleport_methods = [
        (
            "TeleportAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_teleport_async(lua, host, values)
            })?,
        ),
        (
            "ReserveServerAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_reserve_server(lua, host, values)
            })?,
        ),
        (
            "ReserveServer",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_reserve_server(lua, host, values)
            })?,
        ),
        (
            "GetPlayerPlaceInstanceAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_get_player_place_instance(lua, host, values)
            })?,
        ),
        (
            "GetTeleportSetting",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_teleport_setting_get(lua, host, values)
            })?,
        ),
        (
            "SetTeleportSetting",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, values) = split_self(args)?;
                begin_teleport_setting_set(lua, host, values)
            })?,
        ),
        (
            "GetLocalPlayerTeleportData",
            wrapped(lua, host, &wait, |lua, host, _args| {
                begin_local_teleport_data(lua, host)
            })?,
        ),
        (
            "GetArrivingTeleportGui",
            wrapped(lua, host, &wait, |lua, _host, _args| {
                let (_, _) = split_self(_args)?;
                services::pack(lua, [Value::Nil])
            })?,
        ),
        (
            "TeleportCancel",
            wrapped(lua, host, &wait, |lua, _host, args| {
                let (_, _) = split_self(args)?;
                services::pack(lua, std::iter::empty())
            })?,
        ),
        (
            "SetTeleportGui",
            wrapped(lua, host, &wait, |lua, host, args| {
                begin_set_teleport_gui(lua, host, args)
            })?,
        ),
        (
            "Teleport",
            wrapped(lua, host, &wait, |lua, host, args| {
                begin_legacy_teleport(lua, host, "Teleport", args)
            })?,
        ),
        (
            "TeleportPartyAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                begin_legacy_teleport(lua, host, "TeleportPartyAsync", args)
            })?,
        ),
        (
            "TeleportToPlaceInstance",
            wrapped(lua, host, &wait, |lua, host, args| {
                begin_legacy_teleport(lua, host, "TeleportToPlaceInstance", args)
            })?,
        ),
        (
            "TeleportToPrivateServer",
            wrapped(lua, host, &wait, |lua, host, args| {
                begin_legacy_teleport(lua, host, "TeleportToPrivateServer", args)
            })?,
        ),
        (
            "TeleportToSpawnByName",
            wrapped(lua, host, &wait, |lua, host, args| {
                begin_legacy_teleport(lua, host, "TeleportToSpawnByName", args)
            })?,
        ),
        (
            "PromptExperienceDetailsAsync",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (this, values) = split_self(args)?;
                let _ = &this;
                let _universe_id = arg_integer("PromptExperienceDetailsAsync", 2, &at(&values, 1))?;
                let result = crate::enum_api::item_value(
                    lua,
                    host,
                    "PromptExperienceDetailsResult",
                    "PromptClosed",
                )
                .map_err(mlua::Error::from)?;
                services::pack(lua, [Value::UserData(result)])
            })?,
        ),
    ];
    for (name, function) in teleport_methods {
        methods.push((("TeleportService".to_owned(), name.to_owned()), function));
    }
    methods.push((
        ("TeleportOptions".to_owned(), "SetTeleportData".to_owned()),
        wrapped(lua, host, &wait, self_begin(begin_set_teleport_data))?,
    ));
    methods.push((
        ("TeleportOptions".to_owned(), "GetTeleportData".to_owned()),
        wrapped(lua, host, &wait, self_begin(begin_get_teleport_data))?,
    ));

    let product_info = wrapped(lua, host, &wait, |lua, host, args| {
        let (_, values) = split_self(args)?;
        begin_get_product_info(lua, host, values)
    })?;
    let developer_products = wrapped(lua, host, &wait, |lua, host, args| {
        let (_, _) = split_self(args)?;
        begin_developer_products(lua, host)
    })?;
    let owns_pass = wrapped(lua, host, &wait, |lua, host, args| {
        let (_, values) = split_self(args)?;
        begin_user_owns_game_pass(lua, host, values)
    })?;
    let owns_asset = wrapped(lua, host, &wait, |lua, host, args| {
        let (_, values) = split_self(args)?;
        begin_player_owns(lua, host, values, true)
    })?;
    let owns_bundle = wrapped(lua, host, &wait, |lua, host, args| {
        let (_, values) = split_self(args)?;
        begin_player_owns(lua, host, values, false)
    })?;
    let prompt_product = wrapped(lua, host, &wait, |lua, host, args| {
        let (_, values) = split_self(args)?;
        begin_prompt(lua, host, values, PromptEventKind::Product)
    })?;
    let prompt_pass = wrapped(lua, host, &wait, |lua, host, args| {
        let (_, values) = split_self(args)?;
        begin_prompt(lua, host, values, PromptEventKind::GamePass)
    })?;
    let prompt_asset = wrapped(lua, host, &wait, |lua, host, args| {
        let (_, values) = split_self(args)?;
        begin_prompt(lua, host, values, PromptEventKind::Asset)
    })?;
    let prompt_bundle = wrapped(lua, host, &wait, |lua, host, args| {
        let (_, values) = split_self(args)?;
        begin_prompt(lua, host, values, PromptEventKind::Bundle)
    })?;
    let marketplace_methods: [(&str, Function); 13] = [
        ("GetProductInfo", product_info.clone()),
        ("GetProductInfoAsync", product_info),
        ("GetDeveloperProductsAsync", developer_products),
        ("UserOwnsGamePassAsync", owns_pass),
        ("PlayerOwnsAsset", owns_asset.clone()),
        ("PlayerOwnsAssetAsync", owns_asset),
        ("PlayerOwnsBundle", owns_bundle.clone()),
        ("PlayerOwnsBundleAsync", owns_bundle),
        ("PromptProductPurchase", prompt_product),
        ("PromptGamePassPurchase", prompt_pass),
        ("PromptPurchase", prompt_asset),
        ("PromptBundlePurchase", prompt_bundle),
        (
            "IsPurchaseSimulated",
            wrapped(lua, host, &wait, |lua, host, args| {
                let (_, _) = split_self(args)?;
                let _ = host;
                services::pack(lua, [Value::Boolean(true)])
            })?,
        ),
    ];
    for (name, function) in marketplace_methods {
        methods.push((("MarketplaceService".to_owned(), name.to_owned()), function));
    }
    let guard_start = methods.len();

    // Purchase prompts whose UI has no local backend. The call validates the
    // documented arguments, records the prompt and returns; the close event
    // fires at the next Heartbeat when the local client closes the prompt
    // without purchasing anything.
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "PromptPremiumPurchase".to_owned(),
        ),
        lua.create_function(|_, (this, player): (AnyUserData, Value)| {
            let (_, host) = prompt_service(&this, "PromptPremiumPurchase")?;
            let player = prompt_player(&host, &player, "PromptPremiumPurchase", 1)?;
            record_prompt(
                &host,
                &player,
                "PromptPremiumPurchase",
                services::PendingPrompt::Premium {
                    player: player.referent(),
                },
            )
        })?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "PromptRobloxSubscriptionPurchase".to_owned(),
        ),
        lua.create_function(|_, (this, player): (AnyUserData, Value)| {
            let (_, host) = prompt_service(&this, "PromptRobloxSubscriptionPurchase")?;
            let player = prompt_player(&host, &player, "PromptRobloxSubscriptionPurchase", 1)?;
            record_prompt(
                &host,
                &player,
                "PromptRobloxSubscriptionPurchase",
                services::PendingPrompt::RobloxSubscription {
                    player: player.referent(),
                },
            )
        })?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "PromptSubscriptionPurchase".to_owned(),
        ),
        lua.create_function(
            |_, (this, player, subscription): (AnyUserData, Value, String)| {
                let (_, host) = prompt_service(&this, "PromptSubscriptionPurchase")?;
                let player = prompt_player(&host, &player, "PromptSubscriptionPurchase", 1)?;
                record_prompt(
                    &host,
                    &player,
                    "PromptSubscriptionPurchase",
                    services::PendingPrompt::Subscription {
                        player: player.referent(),
                        subscription_id: subscription,
                    },
                )
            },
        )?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "PromptCancelSubscription".to_owned(),
        ),
        lua.create_function(
            |_, (this, player, subscription): (AnyUserData, Value, String)| {
                let (_, host) = prompt_service(&this, "PromptCancelSubscription")?;
                let player = prompt_player(&host, &player, "PromptCancelSubscription", 1)?;
                // Cancelling has no documented close event; the prompt is
                // recorded and discarded at the next Heartbeat unchanged.
                record_prompt(
                    &host,
                    &player,
                    "PromptCancelSubscription",
                    services::PendingPrompt::CancelSubscription {
                        player: player.referent(),
                        subscription_id: subscription,
                    },
                )
            },
        )?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "PromptVIPServerPurchase".to_owned(),
        ),
        lua.create_function(|_, (this, player): (AnyUserData, Value)| {
            let (_, host) = prompt_service(&this, "PromptVIPServerPurchase")?;
            let player = prompt_player(&host, &player, "PromptVIPServerPurchase", 1)?;
            record_prompt(
                &host,
                &player,
                "PromptVIPServerPurchase",
                services::PendingPrompt::VipServer {
                    player: player.referent(),
                },
            )
        })?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "PromptBulkPurchase".to_owned(),
        ),
        lua.create_function(
            |_, (this, player, line_items, options): (AnyUserData, Value, Value, Value)| {
                let (_, host) = prompt_service(&this, "PromptBulkPurchase")?;
                if host.borrow().kind == ScriptContextKind::Client {
                    return Err(mlua::Error::RuntimeError(
                        "PromptBulkPurchase can only be called from the server".to_owned(),
                    ));
                }
                let player = prompt_player(&host, &player, "PromptBulkPurchase", 1)?;
                let items = bulk_line_items(&line_items, "PromptBulkPurchase")?;
                if !matches!(options, Value::Table(_)) {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #3 to 'PromptBulkPurchase' (Dictionary expected, got \
                         {})",
                        options.type_name()
                    )));
                }
                record_prompt(
                    &host,
                    &player,
                    "PromptBulkPurchase",
                    services::PendingPrompt::Bulk {
                        player: player.referent(),
                        items,
                    },
                )
            },
        )?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "PromptRobuxTransferAsync".to_owned(),
        ),
        lua.create_function(
            |_, (this, sender, receiver, amount): (AnyUserData, Value, Value, Value)| {
                let (_, host) = prompt_service(&this, "PromptRobuxTransferAsync")?;
                if host.borrow().kind == ScriptContextKind::Client {
                    return Err(mlua::Error::RuntimeError(
                        "PromptRobuxTransferAsync can only be called from the server".to_owned(),
                    ));
                }
                prompt_player(&host, &sender, "PromptRobuxTransferAsync", 1)?;
                let receiver = arg_integer("PromptRobuxTransferAsync", 2, &receiver)?;
                if receiver <= 0 {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #2 to 'PromptRobuxTransferAsync' \
                         (receiverUserId must be a positive integer)"
                            .to_owned(),
                    ));
                }
                let amount = arg_integer("PromptRobuxTransferAsync", 3, &amount)?;
                if amount <= 0 {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #3 to 'PromptRobuxTransferAsync' (amount must be a \
                         positive integer)"
                            .to_owned(),
                    ));
                }
                // No Robux can move in the local engine.
                Err::<(), _>(unsupported_marketplace("PromptRobuxTransferAsync"))
            },
        )?,
    ));

    // Members that read Roblox's marketplace, subscription, transfer or shop
    // backends. They validate their documented arguments and then fail with a
    // typed error instead of returning invented data.
    methods.push((
        ("MarketplaceService".to_owned(), "OpenShop".to_owned()),
        lua.create_function(|_, (this, player): (AnyUserData, Value)| {
            let (_, host) = prompt_service(&this, "OpenShop")?;
            prompt_player(&host, &player, "OpenShop", 1)?;
            Err::<(), _>(unsupported_marketplace("OpenShop"))
        })?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "RankProductsAsync".to_owned(),
        ),
        lua.create_function(|_, (this, identifiers): (AnyUserData, Table)| {
            let (_, _) = prompt_service(&this, "RankProductsAsync")?;
            let _ = identifiers;
            Err::<(), _>(unsupported_marketplace("RankProductsAsync"))
        })?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "RecommendTopProductsAsync".to_owned(),
        ),
        lua.create_function(|_, (this, info_types): (AnyUserData, Table)| {
            let (_, _) = prompt_service(&this, "RecommendTopProductsAsync")?;
            let _ = info_types;
            Err::<(), _>(unsupported_marketplace("RecommendTopProductsAsync"))
        })?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "CanUsersTransferRobuxAsync".to_owned(),
        ),
        lua.create_function(
            |_, (this, sender, _receiver): (AnyUserData, Value, Value)| {
                let (_, host) = prompt_service(&this, "CanUsersTransferRobuxAsync")?;
                prompt_player(&host, &sender, "CanUsersTransferRobuxAsync", 1)?;
                Err::<(), _>(remote_marketplace(
                    "CanUsersTransferRobuxAsync",
                    "Robux transfer",
                ))
            },
        )?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "GetPassOwnershipAsync".to_owned(),
        ),
        lua.create_function(|_, (this, player, pass): (AnyUserData, Value, Value)| {
            let (_, host) = prompt_service(&this, "GetPassOwnershipAsync")?;
            prompt_player(&host, &player, "GetPassOwnershipAsync", 1)?;
            arg_integer("GetPassOwnershipAsync", 2, &pass)?;
            Err::<(), _>(remote_marketplace(
                "GetPassOwnershipAsync",
                "pass ownership",
            ))
        })?,
    ));
    for (name, has_id) in [
        ("GetRobloxSubscriptionDetailsAsync", false),
        ("GetUserSubscriptionDetailsAsync", true),
        ("GetUserSubscriptionPaymentHistoryAsync", true),
        ("GetUserSubscriptionStatusAsync", true),
    ] {
        methods.push((
            ("MarketplaceService".to_owned(), name.to_owned()),
            lua.create_function(
                move |_, (this, player, subscription): (AnyUserData, Value, Option<String>)| {
                    let (_, host) = prompt_service(&this, name)?;
                    prompt_player(&host, &player, name, 1)?;
                    if has_id && subscription.is_none() {
                        return Err(mlua::Error::RuntimeError(format!(
                            "invalid argument #2 to '{name}' (string expected, got nil)"
                        )));
                    }
                    Err::<(), _>(remote_marketplace(name, "subscription"))
                },
            )?,
        ));
    }
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "GetSubscriptionProductInfoAsync".to_owned(),
        ),
        lua.create_function(|_, (this, subscription): (AnyUserData, String)| {
            let (_, _) = prompt_service(&this, "GetSubscriptionProductInfoAsync")?;
            let _ = subscription;
            Err::<(), _>(remote_marketplace(
                "GetSubscriptionProductInfoAsync",
                "subscription",
            ))
        })?,
    ));
    methods.push((
        (
            "MarketplaceService".to_owned(),
            "GetUsersPriceLevelsAsync".to_owned(),
        ),
        lua.create_function(|_, (this, user_ids): (AnyUserData, Table)| {
            let (_, _) = prompt_service(&this, "GetUsersPriceLevelsAsync")?;
            let _ = user_ids;
            Err::<(), _>(remote_marketplace(
                "GetUsersPriceLevelsAsync",
                "regional pricing",
            ))
        })?,
    ));
    methods.push((
        ("MarketplaceService".to_owned(), "ProcessReceipt".to_owned()),
        lua.create_function(|_, _: MultiValue| -> mlua::Result<()> {
            Err(mlua::Error::RuntimeError(
                "MarketplaceService.ProcessReceipt has no callback assigned".to_owned(),
            ))
        })?,
    ));
    for (_, function) in methods.iter_mut().skip(guard_start) {
        *function = error_guard(lua, function.clone())?;
    }

    let set_metadata = wrapped(lua, host, &wait, self_begin(begin_set_metadata))?;
    let get_metadata = wrapped(lua, host, &wait, self_begin(begin_get_metadata))?;
    let get_user_ids = wrapped(lua, host, &wait, self_begin(begin_get_user_ids))?;
    for class in ["DataStoreSetOptions", "DataStoreIncrementOptions"] {
        methods.push((
            (class.to_owned(), "SetMetadata".to_owned()),
            set_metadata.clone(),
        ));
        methods.push((
            (class.to_owned(), "GetMetadata".to_owned()),
            get_metadata.clone(),
        ));
    }
    methods.push((
        ("DataStoreKeyInfo".to_owned(), "GetMetadata".to_owned()),
        get_metadata,
    ));
    methods.push((
        ("DataStoreKeyInfo".to_owned(), "GetUserIds".to_owned()),
        get_user_ids,
    ));

    methods.push((
        (
            "MarketplaceService".to_owned(),
            "BindReceiptHandler".to_owned(),
        ),
        wrapped(lua, host, &wait, |lua, host, args| {
            let (_, values) = split_self(args)?;
            begin_bind_receipt_handler(lua, host, values)
        })?,
    ));

    let bind = wrapped(lua, host, &wait, |lua, host, args| {
        let (_, values) = split_self(args)?;
        begin_bind_to_close(lua, host, at(&values, 0))
    })?;
    methods.push((
        ("DataModel".to_owned(), "BindToClose".to_owned()),
        bind.clone(),
    ));
    methods.push((("RunService".to_owned(), "BindToClose".to_owned()), bind));

    // CollectionService tag methods address the tree-wide tag set.
    let add_tag = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua, (this, instance, tag): (AnyUserData, Value, String)| {
                collection_service(&this, "AddTag")?;
                let instance = dom_instance_argument(&instance, "AddTag", 1)?;
                instance.add_tag(&tag).lua()?;
                flush(lua, &host)?;
                Ok(())
            },
        )?
    };
    let remove_tag = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua, (this, instance, tag): (AnyUserData, Value, String)| {
                collection_service(&this, "RemoveTag")?;
                let instance = dom_instance_argument(&instance, "RemoveTag", 1)?;
                instance.remove_tag(&tag).lua()?;
                flush(lua, &host)?;
                Ok(())
            },
        )?
    };
    let get_tags = {
        lua.create_function(move |lua, (this, instance): (AnyUserData, Value)| {
            collection_service(&this, "GetTags")?;
            let instance = dom_instance_argument(&instance, "GetTags", 1)?;
            tags_table(lua, instance.tags())
        })?
    };
    let has_tag = {
        lua.create_function(
            move |_, (this, instance, tag): (AnyUserData, Value, String)| {
                collection_service(&this, "HasTag")?;
                let instance = dom_instance_argument(&instance, "HasTag", 1)?;
                Ok(instance.has_tag(&tag))
            },
        )?
    };
    let get_tagged = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (this, tag): (AnyUserData, String)| {
            collection_service(&this, "GetTagged")?;
            let dom = Rc::clone(&host.borrow().dom);
            let table = lua.create_table()?;
            for (index, instance) in dom.get_tagged(&tag).into_iter().enumerate() {
                table.raw_set(
                    index + 1,
                    Value::UserData(instance_api::instance_value(lua, &host, &instance)?),
                )?;
            }
            Ok(table)
        })?
    };
    let get_all_tags = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, this: AnyUserData| {
            collection_service(&this, "GetAllTags")?;
            let dom = Rc::clone(&host.borrow().dom);
            tags_table(lua, dom.get_all_tags())
        })?
    };
    let instance_added_signal = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (this, tag): (AnyUserData, String)| {
            collection_service(&this, "GetInstanceAddedSignal")?;
            let signal = host.borrow().dom.get_instance_added_signal(&tag);
            let value = signal_api::signal_value(lua, &host, HostSignal::Dom(signal)).lua()?;
            Ok(Value::UserData(value))
        })?
    };
    let instance_removed_signal = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (this, tag): (AnyUserData, String)| {
            collection_service(&this, "GetInstanceRemovedSignal")?;
            let signal = host.borrow().dom.get_instance_removed_signal(&tag);
            let value = signal_api::signal_value(lua, &host, HostSignal::Dom(signal)).lua()?;
            Ok(Value::UserData(value))
        })?
    };
    for (name, function) in [
        ("AddTag", add_tag),
        ("RemoveTag", remove_tag),
        ("GetTags", get_tags),
        ("HasTag", has_tag),
        ("GetTagged", get_tagged),
        ("GetAllTags", get_all_tags),
        ("GetInstanceAddedSignal", instance_added_signal),
        ("GetInstanceRemovedSignal", instance_removed_signal),
    ] {
        methods.push((("CollectionService".to_owned(), name.to_owned()), function));
    }
    // Player:GetMouse returns the shared PlayerMouse for the local player.
    // It reads the input provider and camera live, so X/Y/Hit/Target match
    // the frame the player sees.
    let get_mouse = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, this: AnyUserData| {
            let data = this
                .borrow::<InstanceData>()
                .map_err(|_| mlua::Error::RuntimeError("GetMouse expects a Player".to_owned()))?;
            if data.instance.class_name() != "Player" {
                return Err(mlua::Error::RuntimeError(
                    "GetMouse expects a Player".to_owned(),
                ));
            }
            let referent = data.instance.referent();
            drop(data);
            Ok(Value::UserData(crate::mouse::mouse_value(
                lua, &host, referent,
            )?))
        })?
    };
    methods.push((("Player".to_owned(), "GetMouse".to_owned()), get_mouse));
    // Players:GetUserThumbnailAsync returns a canonical rbxthumb reference
    // for the requested user and size. The content provider starts the fetch
    // immediately, and the second result reports whether the image is ready.
    let get_user_thumbnail = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua,
                  (_this, user_id, thumbnail_type, thumbnail_size): (
                AnyUserData,
                i64,
                Value,
                Value,
            )|
                  -> mlua::Result<MultiValue> {
                if user_id < 0 {
                    return Err(mlua::Error::RuntimeError(
                        "invalid argument #1 to 'GetUserThumbnailAsync' (user id must be positive)"
                            .to_owned(),
                    ));
                }
                let kind =
                    enum_item_value(&thumbnail_type, "ThumbnailType", "GetUserThumbnailAsync")?;
                let kind = match kind {
                    0 => "AvatarHeadShot",
                    1 => "AvatarBust",
                    2 => "Avatar",
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "invalid argument #2 to 'GetUserThumbnailAsync' (unknown ThumbnailType)"
                                .to_owned(),
                        ));
                    }
                };
                let size =
                    enum_item_value(&thumbnail_size, "ThumbnailSize", "GetUserThumbnailAsync")?;
                let side = match size {
                    0 => 48,
                    1 => 180,
                    2 => 420,
                    3 => 60,
                    4 => 100,
                    5 => 150,
                    6 => 352,
                    _ => {
                        return Err(mlua::Error::RuntimeError(
                            "invalid argument #3 to 'GetUserThumbnailAsync' (unknown ThumbnailSize)"
                                .to_owned(),
                        ));
                    }
                };
                let content = format!("rbxthumb://type={kind}&id={user_id}&w={side}&h={side}");
                let ready = {
                    let state = host.borrow_mut();
                    match state.content.clone() {
                        Some(provider) => {
                            provider
                                .borrow_mut()
                                .request(&content, crate::content::ContentKind::Image);
                            matches!(
                                provider.borrow_mut().status(&content),
                                crate::content::ContentStatus::Success
                            )
                        }
                        None => false,
                    }
                };
                Ok(MultiValue::from_vec(vec![
                    Value::String(lua.create_string(&content)?),
                    Value::Boolean(ready),
                ]))
            },
        )?
    };
    methods.push((
        ("Players".to_owned(), "GetUserThumbnailAsync".to_owned()),
        get_user_thumbnail,
    ));
    // TextService measures through the renderer's font engine so a script's
    // extent and the drawn label agree.
    let text_size = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua,
                  (_this, text, size, font, frame): (AnyUserData, String, Value, Value, Value)|
                  -> mlua::Result<MultiValue> {
                let size = text_size_argument(&size, "GetTextSize")?;
                let font = text_font_argument(&font, "GetTextSize")?;
                let frame = frame_argument(&frame, "GetTextSize")?.x;
                let (bounds, line_height) = crate::text::measure(&host, &text, size, font, frame);
                Ok(MultiValue::from_vec(vec![
                    Value::UserData(crate::datatypes::create_userdata(lua, bounds)?),
                    Value::UserData(crate::datatypes::create_userdata(lua, line_height)?),
                ]))
            },
        )?
    };
    let text_bounds = {
        let host = Rc::clone(host);
        lua.create_function(move |lua, (_this, params): (AnyUserData, Table)| {
            let text: String = params.get("Text").unwrap_or_default();
            let size = match params.get::<Value>("Size")? {
                Value::Nil => params.get::<Value>("TextSize")?,
                value => value,
            };
            let size = text_size_argument(&size, "GetTextBoundsAsync")?;
            let font = text_font_argument(&params.get::<Value>("Font")?, "GetTextBoundsAsync")?;
            let frame = match params.get::<Value>("FrameSize")? {
                Value::Nil => match params.get::<Value>("Width")? {
                    Value::Nil => 0.0,
                    Value::Number(width) => width as f32,
                    Value::Integer(width) => width as f32,
                    _ => 0.0,
                },
                value => frame_argument(&value, "GetTextBoundsAsync")?.x,
            };
            let (bounds, _) = crate::text::measure(&host, &text, size, font, frame);
            Ok(Value::UserData(crate::datatypes::create_userdata(
                lua, bounds,
            )?))
        })?
    };
    methods.push((
        ("TextService".to_owned(), "GetTextSize".to_owned()),
        text_size,
    ));
    methods.push((
        ("TextService".to_owned(), "GetTextBoundsAsync".to_owned()),
        text_bounds,
    ));
    // The offset form returns the top-left adjustment used when a label's
    // text is vertically centred. The renderer's own layout applies the same
    // line metric, so the host reports a zero adjustment for a single line.
    let text_size_offset = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua,
                  (_this, text, size, font, frame): (AnyUserData, String, Value, Value, Value)|
                  -> mlua::Result<Value> {
                let size = text_size_argument(&size, "GetTextSizeOffsetAsync")?;
                let font = text_font_argument(&font, "GetTextSizeOffsetAsync")?;
                let frame = frame_argument(&frame, "GetTextSizeOffsetAsync")?.x;
                let _ = crate::text::measure(&host, &text, size, font, frame);
                Ok(Value::UserData(crate::datatypes::create_userdata(
                    lua,
                    rbx_math::Vector2::ZERO,
                )?))
            },
        )?
    };
    methods.push((
        (
            "TextService".to_owned(),
            "GetTextSizeOffsetAsync".to_owned(),
        ),
        text_size_offset,
    ));
    // PolicyService answers geolocation and platform policy for one player.
    // The desktop client without an account has no regional policy document,
    // so these are the values the official client uses for a normal
    // non-China desktop user.
    let policy_for_player = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua, (this, player): (AnyUserData, Value)| -> mlua::Result<Table> {
                policy_service(&this, "GetPolicyInfoForPlayerAsync")?;
                let player = dom_instance_argument(&player, "GetPolicyInfoForPlayerAsync", 1)?;
                if player.class_name() != "Player" {
                    return Err(mlua::Error::RuntimeError(
                        "Instance was not a player".to_owned(),
                    ));
                }
                if host.borrow().kind == ScriptContextKind::Client {
                    let local = host
                        .borrow()
                        .network
                        .as_ref()
                        .and_then(|network| network.borrow().local_player());
                    if local != Some(player.referent()) {
                        return Err(mlua::Error::RuntimeError(
                            "This method cannot be called on the client for a non-local player"
                                .to_owned(),
                        ));
                    }
                }
                policy_info_table(lua)
            },
        )?
    };
    let policy_for_server = {
        lua.create_function(move |lua, this: AnyUserData| -> mlua::Result<Table> {
            policy_service(&this, "GetPolicyInfoForServerRobloxOnlyAsync")?;
            policy_info_table(lua)
        })?
    };
    let policy_can_view_brand_project = {
        lua.create_function(
            move |_, (this, _player, _brand): (AnyUserData, Value, String)| -> mlua::Result<bool> {
                policy_service(&this, "CanViewBrandProjectAsync")?;
                // Brand projects need an authenticated brand identity; an
                // offline client can never see one.
                Ok(false)
            },
        )?
    };
    methods.push((
        (
            "PolicyService".to_owned(),
            "GetPolicyInfoForPlayerAsync".to_owned(),
        ),
        policy_for_player,
    ));
    methods.push((
        (
            "PolicyService".to_owned(),
            "GetPolicyInfoForServerRobloxOnlyAsync".to_owned(),
        ),
        policy_for_server,
    ));
    methods.push((
        (
            "PolicyService".to_owned(),
            "CanViewBrandProjectAsync".to_owned(),
        ),
        policy_can_view_brand_project,
    ));
    // ScriptService:ResolveModulePath resolves a module path relative to an
    // instance. The reference client keeps it behind the
    // `ScriptServiceResolveModulePath` flag and raises
    // `ScriptService:ResolveModulePath is not enabled` while the flag is off,
    // which is the default.
    let resolve_module_path = {
        let host = Rc::clone(host);
        lua.create_function(
            move |lua,
                  (this, relative_to, path): (AnyUserData, Value, String)|
                  -> mlua::Result<Value> {
                {
                    let data = this.borrow::<InstanceData>().map_err(|_| {
                        mlua::Error::RuntimeError(
                            "ResolveModulePath is a ScriptService method".to_owned(),
                        )
                    })?;
                    if data.instance.class_name() != "ScriptService" {
                        return Err(mlua::Error::RuntimeError(
                            "ResolveModulePath is a ScriptService method".to_owned(),
                        ));
                    }
                }
                let enabled = matches!(
                    host.borrow()
                        .flags
                        .effective("ScriptServiceResolveModulePath"),
                    Some(crate::flags::FlagValue::Bool(true))
                );
                if !enabled {
                    return Err(mlua::Error::RuntimeError(
                        "ScriptService:ResolveModulePath is not enabled".to_owned(),
                    ));
                }
                let base = dom_instance_argument(&relative_to, "ResolveModulePath", 1)?;
                let Some(resolved) = resolve_relative_module(&base, &path) else {
                    return Ok(Value::Nil);
                };
                Ok(Value::UserData(instance_api::instance_value(
                    lua, &host, &resolved,
                )?))
            },
        )?
    };
    methods.push((
        ("ScriptService".to_owned(), "ResolveModulePath".to_owned()),
        resolve_module_path,
    ));
    // Voice chat is not available to an offline client. The CoreVoiceManager
    // treats a false answer as "the user is not eligible" and leaves the voice
    // UI hidden.
    let voice_enabled_for_user = {
        lua.create_function(
            move |_, (_this, user_id): (AnyUserData, i64)| -> mlua::Result<bool> {
                let _ = user_id;
                Ok(false)
            },
        )?
    };
    methods.push((
        (
            "VoiceChatService".to_owned(),
            "IsVoiceEnabledForUserIdAsync".to_owned(),
        ),
        voice_enabled_for_user,
    ));
    // `Stats` is a diagnostic surface. Analytics code reads the browser
    // tracker id, and the Developer Console and emotes analytics query memory
    // figures. An offline client has no tracker and no captured memory, so the
    // typed answers are zero and the category lists are empty.
    let stats_methods: [(&str, Function); 10] = [
        (
            "GetBrowserTrackerId",
            lua.create_function(|_, (_this,): (AnyUserData,)| Ok(0i64))?,
        ),
        (
            "GetHarmonyQualityLevel",
            lua.create_function(|_, (_this,): (AnyUserData,)| Ok(0i64))?,
        ),
        (
            "GetMemoryCategoryNames",
            lua.create_function(|lua, (_this,): (AnyUserData,)| lua.create_table())?,
        ),
        (
            "GetMemoryUsageMbAllCategories",
            lua.create_function(|lua, (_this,): (AnyUserData,)| lua.create_table())?,
        ),
        (
            "GetMemoryUsageMbAllCategoriesFiltered",
            lua.create_function(|lua, (_this, _filter): (AnyUserData, Value)| lua.create_table())?,
        ),
        (
            "GetMemoryUsageMbFiltered",
            lua.create_function(|lua, (_this, _filter): (AnyUserData, Value)| lua.create_table())?,
        ),
        (
            "GetMemoryUsageMbForTag",
            lua.create_function(|_, (_this, _tag): (AnyUserData, String)| Ok(0.0f64))?,
        ),
        (
            "GetTotalMemoryUsageMb",
            lua.create_function(|_, (_this,): (AnyUserData,)| Ok(0.0f64))?,
        ),
        (
            "ResetHarmonyMemoryTarget",
            lua.create_function(|_, (_this,): (AnyUserData,)| Ok(()))?,
        ),
        (
            "SetHarmonyMemoryTarget",
            lua.create_function(|_, (_this, _target): (AnyUserData, i64)| Ok(()))?,
        ),
    ];
    for (name, function) in stats_methods {
        methods.push((("Stats".to_owned(), name.to_owned()), function));
    }
    let paginated_memory =
        lua.create_function(|lua, (_this, _cursor): (AnyUserData, Option<String>)| {
            lua.create_table()
        })?;
    methods.push((
        ("Stats".to_owned(), "GetPaginatedMemoryByTexture".to_owned()),
        paginated_memory,
    ));

    // These service members are declared only in their legacy lowercase
    // spelling, so no capitalisation alias exists. The documented semantics
    // are part of the engine API:
    //
    // `TestService:isFeatureEnabled` is owned by `test_service_api`, which
    // consults the engine feature table and the fast flags.
    // `TestService:getTestSessionProviderStats` is owned by
    // `test_service_api`, which raises the reference's play-testing
    // requirement string.
    // - `AuroraScriptService:getBehaviors`, `getBehaviorsForInstance` and
    //   `getInstancesForBehavior` return the Aurora behaviour objects. This
    //   engine implements no Aurora runtime, so each query is empty.
    //   <https://create.roblox.com/docs/reference/engine/classes/AuroraScriptService>
    for name in [
        "getBehaviors",
        "getBehaviorsForInstance",
        "getInstancesForBehavior",
    ] {
        methods.push((
            ("AuroraScriptService".to_owned(), name.to_owned()),
            lua.create_function(|lua, (_this, _argument): (AnyUserData, Value)| {
                lua.create_table()
            })?,
        ));
    }

    let mut state = host.borrow_mut();
    for (key, function) in methods {
        state.functions.service_methods.insert(key, function);
    }
    Ok(())
}

/// Resolves the documented relative module path form: `./Name` stays at the
/// base, `../Name` climbs one ancestor, and dots inside a path descend through
/// children by name. A missing segment resolves to `nil`.
fn resolve_relative_module(base: &Instance, path: &str) -> Option<Instance> {
    let mut node = base.clone();
    let mut rest = path.trim();
    while let Some(stripped) = rest.strip_prefix("./") {
        rest = stripped;
    }
    while let Some(stripped) = rest.strip_prefix("../") {
        node = node.parent()?;
        rest = stripped;
    }
    if rest.is_empty() || rest == "." {
        return Some(node);
    }
    if rest == ".." {
        return node.parent();
    }
    for segment in rest.split('.') {
        match segment {
            "" | "." => {}
            ".." => node = node.parent()?,
            name => node = node.find_first_child(name, false)?,
        }
    }
    Some(node)
}

/// Requires the receiver of a `PolicyService` method.
fn policy_service(this: &AnyUserData, member: &str) -> mlua::Result<()> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects a PolicyService")))?;
    if data.instance.class_name() != "PolicyService" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a PolicyService method"
        )));
    }
    Ok(())
}

/// The policy document for a normal non-China desktop user.
///
/// The values mirror the fields `PolicyService:GetPolicyInfoForPlayerAsync`
/// documents. Without an authenticated account the client has no
/// geolocation-specific document, so every field takes the default the
/// official desktop client applies to an unrestricted account:
///
/// | Field | Default | Why |
/// |:--|:--|:--|
/// | `AreAdsAllowed` | `true` | Immersive ads are available on desktop. |
/// | `ArePaidRandomItemsRestricted` | `false` | No age-based paid-random-item restriction. |
/// | `IsContentSharingAllowed` | `true` | Screenshots and content sharing are available. |
/// | `IsEligibleToPurchaseCommerceProduct` | `true` | Commerce products are purchasable. |
/// | `IsEligibleToPurchaseSubscription` | `true` | Subscriptions are purchasable. |
/// | `IsPaidItemTradingAllowed` | `true` | Trading is not restricted by policy. |
/// | `IsPhotoToAvatarAllowed` | `false` | Needs a server-side age check, absent offline. |
/// | `IsSubjectToChinaPolicies` | `false` | Not a Luobu/China session. |
/// | `AllowedExternalLinkReferences` | `{}` | Legacy field; the API always returns empty. |
/// | `IsEndlessContentLoadAllowed` | `true` | Feeds may load endless content. |
/// | `IsEndlessContentAutoplayAllowed` | `true` | Autoplay media is permitted on desktop. |
///
/// An authenticated client could replace the dictionary with the public
/// policy document; this host has no account layer, so the defaults above are
/// the whole answer.
fn policy_info_table(lua: &Lua) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("AreAdsAllowed", true)?;
    table.set("ArePaidRandomItemsRestricted", false)?;
    table.set("IsContentSharingAllowed", true)?;
    table.set("IsEligibleToPurchaseCommerceProduct", true)?;
    table.set("IsEligibleToPurchaseSubscription", true)?;
    table.set("IsPaidItemTradingAllowed", true)?;
    table.set("IsPhotoToAvatarAllowed", false)?;
    table.set("IsSubjectToChinaPolicies", false)?;
    table.set("AllowedExternalLinkReferences", lua.create_table()?)?;
    table.set("IsEndlessContentLoadAllowed", true)?;
    table.set("IsEndlessContentAutoplayAllowed", true)?;
    Ok(table)
}

/// Reads an enum item argument of the named enumeration.
fn enum_item_value(value: &Value, enum_name: &str, member: &'static str) -> mlua::Result<u32> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.{enum_name} expected)"
        )));
    };
    let item = userdata
        .borrow::<crate::enum_api::EnumItemData>()
        .map_err(|_| {
            mlua::Error::RuntimeError(format!(
                "invalid argument to '{member}' (Enum.{enum_name} expected)"
            ))
        })?;
    if item.enum_name != enum_name {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.{enum_name} expected)"
        )));
    }
    Ok(item.value)
}

/// Reads a `TextService` size argument.
fn text_size_argument(value: &Value, member: &'static str) -> mlua::Result<f32> {
    let size = match value {
        Value::Number(size) => *size as f32,
        Value::Integer(size) => *size as f32,
        other => {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument to '{member}' (number expected, got {})",
                other.type_name()
            )));
        }
    };
    Ok(size.max(1.0))
}

/// Reads a `TextService` frame argument; nil means no wrapping.
fn frame_argument(value: &Value, member: &'static str) -> mlua::Result<rbx_math::Vector2> {
    match value {
        Value::Nil => Ok(rbx_math::Vector2::ZERO),
        Value::UserData(userdata)
            if userdata.is::<crate::datatypes::LuaType<rbx_math::Vector2>>() =>
        {
            Ok(userdata
                .borrow::<crate::datatypes::LuaType<rbx_math::Vector2>>()?
                .0)
        }
        _ => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Vector2 expected)"
        ))),
    }
}

/// Reads a `TextService` font argument: a legacy `Enum.Font` item or a
/// modern `Font` datatype. An omitted font uses the default UI family.
fn text_font_argument(value: &Value, member: &'static str) -> mlua::Result<crate::text::TextFont> {
    match value {
        Value::Nil => Ok(crate::text::TextFont::Legacy(None)),
        Value::UserData(userdata) if userdata.is::<crate::enum_api::EnumItemData>() => {
            let item = userdata.borrow::<crate::enum_api::EnumItemData>()?;
            if item.enum_name != "Font" {
                return Err(mlua::Error::RuntimeError(format!(
                    "invalid argument to '{member}' (Enum.Font expected)"
                )));
            }
            Ok(crate::text::TextFont::Legacy(Some(item.value)))
        }
        Value::UserData(userdata)
            if userdata.is::<crate::datatypes::LuaType<rbx_variant::Font>>() =>
        {
            let font = userdata
                .borrow::<crate::datatypes::LuaType<rbx_variant::Font>>()?
                .0
                .clone();
            Ok(crate::text::TextFont::Face {
                family: font.family,
                weight: font.weight,
                italic: font.style == rbx_variant::FontStyle::Italic,
            })
        }
        _ => Err(mlua::Error::RuntimeError(format!(
            "invalid argument to '{member}' (Enum.Font expected)"
        ))),
    }
}

/// Requires the receiver of a `CollectionService` method.
fn collection_service(this: &AnyUserData, member: &str) -> mlua::Result<()> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects a CollectionService")))?;
    if data.instance.class_name() != "CollectionService" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a CollectionService method"
        )));
    }
    Ok(())
}

/// Reads an `Instance` argument of a service method.
fn dom_instance_argument(value: &Value, method: &str, position: usize) -> mlua::Result<Instance> {
    match value {
        Value::UserData(userdata) if userdata.is::<InstanceData>() => {
            Ok(userdata.borrow::<InstanceData>()?.instance.clone())
        }
        other => Err(type_error(method, position, "Instance", other)),
    }
}

/// Builds an array of tag strings.
fn tags_table(lua: &Lua, tags: Vec<String>) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (index, tag) in tags.into_iter().enumerate() {
        table.raw_set(index + 1, lua.create_string(&tag)?)?;
    }
    Ok(table)
}

/// The wrapped Luau function for a service member of `instance`.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    // Callback members read back the assigned function. `ProcessReceipt`
    // lives in the service host, the other callbacks in the generic callback
    // table; with nothing assigned the installed function raises.
    if class == "MarketplaceService"
        && key == "ProcessReceipt"
        && let Some(callback) = host.borrow().service_host.process_receipt.clone()
    {
        return Some(callback);
    }
    if class == "SocialService"
        && key == "OnCallInviteInvoked"
        && let Some(callback) = host
            .borrow()
            .callback_values
            .get(&(instance.referent(), key.to_owned()))
            .cloned()
    {
        return Some(callback);
    }
    let function = {
        let state = host.borrow();
        state
            .functions
            .service_methods
            .get(&(class.to_owned(), key.to_owned()))?
            .clone()
    };
    Some(function)
}

/// A host-computed service property.
pub(crate) fn property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let class = instance.class_name();
    match (class, key) {
        // The live client runs no Studio test session, so the test runner is
        // disabled. `TestService`'s class reference documents that every test
        // API throws while this property is false.
        ("TestService", "Enabled") => Ok(Some(Value::Boolean(false))),
        ("HttpService", "HttpEnabled") => {
            let enabled = runtime(host)
                .and_then(|runtime| runtime.http())
                .map(|http| http.http_enabled())
                .unwrap_or(false);
            Ok(Some(Value::Boolean(enabled)))
        }
        ("MarketplaceService", "ProcessReceipt") => {
            let callback = host.borrow().service_host.process_receipt.clone();
            // An unassigned callback falls through to the generic member
            // path, which keeps the declared callback present as a function.
            Ok(callback.map(Value::Function))
        }
        ("DataStoreService", "AutomaticRetry" | "LegacyNamingScheme") => {
            Ok(Some(Value::Boolean(false)))
        }
        (
            "DataStorePages"
            | "DataStoreKeyPages"
            | "DataStoreListingPages"
            | "DataStoreVersionPages"
            | "MemoryStoreHashMapPages"
            | "Pages",
            "IsFinished" | "Cursor",
        ) => {
            let state = page_state(host, instance);
            Ok(Some(match (key, state) {
                ("IsFinished", Some(state)) => Value::Boolean(state.is_finished()),
                ("Cursor", Some(state)) => Value::String(lua.create_string(state.cursor())?),
                ("Cursor", None) => Value::String(lua.create_string("")?),
                _ => Value::Boolean(false),
            }))
        }
        _ => Ok(None),
    }
}

/// A host-computed service property write.
pub(crate) fn write_member(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
    name: &str,
    value: &Value,
    from_script: bool,
) -> Result<bool, ScriptError> {
    let class = instance.class_name();
    match (class, name) {
        ("DataStoreService", "AutomaticRetry" | "LegacyNamingScheme") => {
            let _ = (lua, host);
            if from_script {
                Err(ScriptError::ReadOnlyProperty(name.to_owned()))
            } else {
                Ok(true)
            }
        }
        ("HttpService", "HttpEnabled") => {
            let _ = (lua, host);
            if from_script {
                Err(ScriptError::ReadOnlyProperty(name.to_owned()))
            } else {
                Ok(true)
            }
        }
        // A live session cannot be turned into a Studio playtest from a
        // script; only a test harness can enable the runner.
        ("TestService", "Enabled") => {
            let _ = (lua, host);
            if from_script {
                Err(ScriptError::ReadOnlyProperty(name.to_owned()))
            } else {
                Ok(true)
            }
        }
        ("MarketplaceService", "ProcessReceipt") => {
            let kind = host.borrow().kind;
            if kind == ScriptContextKind::Client {
                return Err(ScriptError::Lua(
                    "MarketplaceService: ProcessReceipt can only be set from the server".to_owned(),
                ));
            }
            match value {
                Value::Nil => {
                    host.borrow_mut().service_host.process_receipt = None;
                    Ok(true)
                }
                Value::Function(callback) => {
                    host.borrow_mut().service_host.process_receipt = Some(callback.clone());
                    Ok(true)
                }
                _ => Err(ScriptError::InvalidPropertyType {
                    property: name.to_owned(),
                    expected: "function or nil",
                }),
            }
        }
        _ => {
            let _ = lua;
            Ok(false)
        }
    }
}

/// Reads a `Bound` callback's parameter count for `BindToClose`.
fn callback_takes_reason(callback: &Function) -> bool {
    let info = callback.info();
    info.is_vararg || info.num_params >= 1
}

fn begin_bind_to_close(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    callback: Value,
) -> mlua::Result<Value> {
    let Value::Function(callback) = callback else {
        return Err(mlua::Error::RuntimeError(
            "BindToClose: callback must be a function".to_owned(),
        ));
    };
    if host.borrow().service_host.closing {
        return Err(mlua::Error::RuntimeError(
            "BindToClose: the server is already shutting down".to_owned(),
        ));
    }
    let takes_reason = callback_takes_reason(&callback);
    host.borrow_mut()
        .service_host
        .bindings
        .push(services::BindToCloseEntry {
            callback,
            takes_reason,
        });
    services::pack(lua, std::iter::empty())
}

/// Runs the frame-start service phase.
pub(crate) fn begin_frame(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let elapsed = (host.borrow().time * 1000.0).round() as i64;
    if let Some(runtime) = runtime(host) {
        runtime.set_elapsed_ms(elapsed);
    }
    resume_waits(lua, host)
}

/// Runs the post-simulation service phase (teleport handoff drain).
pub(crate) fn post_simulation(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let Some(runtime) = runtime(host) else {
        return Ok(());
    };
    let Some(provider) = runtime.teleport() else {
        return Ok(());
    };
    let events = provider.drain_events(runtime.now_ms());
    for event in events {
        match event {
            ServiceEvent::TeleportInitFailed {
                player,
                result,
                message,
                place_id,
            } => {
                let Some(service) = service_instance(host, "TeleportService") else {
                    continue;
                };
                let player_value = player_value(lua, host, player)?;
                let result_value = if let Some(result) = result_name(result) {
                    enum_api::item_value(lua, host, "TeleportResult", result)?
                } else {
                    return Ok(());
                };
                let _ = signal_api::fire_named(
                    lua,
                    host,
                    service,
                    "TeleportInitFailed",
                    vec![
                        player_value,
                        Value::UserData(result_value),
                        Value::String(lua.create_string(&message)?),
                        Value::Number(place_id as f64),
                        Value::Nil,
                    ],
                );
            }
            ServiceEvent::TeleportInProgress {
                player,
                place_id,
                spawn_name,
                teleport_data,
                reserved_server_id,
                vip_server_id,
                server_instance_id,
            } => {
                let Some(service) = service_instance(host, "TeleportService") else {
                    continue;
                };
                let player_instance = player_instance(host, player);
                let player_value = match &player_instance {
                    Some(instance) => {
                        Value::UserData(instance_api::instance_value(lua, host, instance)?)
                    }
                    None => Value::Nil,
                };
                let info = lua.create_table()?;
                info.set("PlaceId", place_id)?;
                info.set(
                    "SpawnName",
                    match &spawn_name {
                        Some(name) => Value::String(lua.create_string(name)?),
                        None => Value::Nil,
                    },
                )?;
                info.set(
                    "TeleportData",
                    match &teleport_data {
                        Some(value) => services::service_to_lua(lua, value)?,
                        None => Value::Nil,
                    },
                )?;
                info.set(
                    "ReservedServerId",
                    match &reserved_server_id {
                        Some(value) => Value::String(lua.create_string(value)?),
                        None => Value::Nil,
                    },
                )?;
                info.set(
                    "VipServerId",
                    match &vip_server_id {
                        Some(value) => Value::String(lua.create_string(value)?),
                        None => Value::Nil,
                    },
                )?;
                info.set(
                    "ServerInstanceId",
                    match &server_instance_id {
                        Some(value) => Value::String(lua.create_string(value)?),
                        None => Value::Nil,
                    },
                )?;
                let _ = signal_api::fire_named(
                    lua,
                    host,
                    service,
                    "TeleportInProgress",
                    vec![player_value, Value::Table(info)],
                );
                if let Some(instance) = player_instance {
                    if let Some(players) = service_instance(host, "Players") {
                        let player_value = instance_api::instance_value(lua, host, &instance)?;
                        let _ = signal_api::fire_named(
                            lua,
                            host,
                            players,
                            "PlayerRemoving",
                            vec![Value::UserData(player_value)],
                        );
                    }
                    let _ = instance.destroy();
                }
            }
            ServiceEvent::PromptFinished { .. } | ServiceEvent::ReceiptCreated { .. } => {}
        }
    }
    Ok(())
}

fn result_name(value: u32) -> Option<&'static str> {
    Some(match value {
        1 => "Failure",
        2 => "GameNotFound",
        4 => "GameFull",
        5 => "Unauthorized",
        6 => "Flooded",
        7 => "IsTeleporting",
        _ => return None,
    })
}

/// The `TeleportService` or other singleton instance, creating it when needed.
fn service_instance(host: &Rc<RefCell<HostState>>, class: &str) -> Option<Ref> {
    let data_model = host.borrow().data_model.clone();
    data_model
        .get_service(class)
        .ok()
        .flatten()
        .map(|instance| instance.referent())
}

/// The user id of a `Player` instance.
fn player_user_id(instance: &Instance) -> Option<u64> {
    match instance.get_property("UserId") {
        Some(Variant::Int64(value)) if value >= 0 => Some(value as u64),
        Some(Variant::Int32(value)) if value >= 0 => Some(value as u32 as u64),
        Some(Variant::Float64(value)) if value >= 0.0 && value.fract() == 0.0 => Some(value as u64),
        _ => None,
    }
}

/// The `Player` instance for a user id, when the player is in this server.
fn player_instance(host: &Rc<RefCell<HostState>>, user_id: u64) -> Option<Instance> {
    let data_model = host.borrow().data_model.clone();
    data_model
        .children()
        .into_iter()
        .find(|child| child.class_name() == "Player" && player_user_id(child) == Some(user_id))
}

/// The `Player` userdata for a user id, when the player is in this server.
fn player_value(lua: &Lua, host: &Rc<RefCell<HostState>>, user_id: u64) -> mlua::Result<Value> {
    match player_instance(host, user_id) {
        Some(instance) => Ok(Value::UserData(instance_api::instance_value(
            lua, host, &instance,
        )?)),
        None => Ok(Value::Nil),
    }
}

/// Runs the Heartbeat service phase: messaging delivery and prompt resolution.
pub(crate) fn heartbeat(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    resolve_local_prompts(lua, host)?;
    let Some(runtime) = runtime(host) else {
        return Ok(());
    };
    if let Some(provider) = runtime.messaging() {
        prune_subscriptions(host, &provider);
        let deliveries = provider.deliver(runtime.now_ms());
        deliver_messages(lua, host, &provider, deliveries)?;
    }
    if let Some(provider) = runtime.marketplace() {
        let events = provider.resolve_prompts(runtime.now_ms());
        fire_marketplace_events(lua, host, &provider, events)?;
    }
    Ok(())
}

/// Fires the close events of the prompts recorded for a missing backend.
///
/// Each prompt belongs to one context, so a server-recorded prompt closes on
/// the server and a client-recorded prompt closes on that client. A player
/// who left before the Heartbeat discards their prompt without an event.
fn resolve_local_prompts(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let pending = std::mem::take(&mut host.borrow_mut().service_host.pending_prompts);
    if pending.is_empty() {
        return Ok(());
    }
    let Some(service) = service_instance(host, "MarketplaceService") else {
        return Ok(());
    };
    for prompt in pending {
        match prompt {
            services::PendingPrompt::Premium { player } => {
                if host.borrow().instance(player).is_none() {
                    continue;
                }
                signal_api::fire_named(
                    lua,
                    host,
                    service,
                    "PromptPremiumPurchaseFinished",
                    Vec::new(),
                )?;
            }
            services::PendingPrompt::RobloxSubscription { player } => {
                let Some(value) = live_player_value(lua, host, player)? else {
                    continue;
                };
                signal_api::fire_named(
                    lua,
                    host,
                    service,
                    "PromptRobloxSubscriptionPurchaseFinished",
                    vec![value, Value::Boolean(false)],
                )?;
            }
            services::PendingPrompt::Subscription {
                player,
                subscription_id,
            } => {
                let Some(value) = live_player_value(lua, host, player)? else {
                    continue;
                };
                signal_api::fire_named(
                    lua,
                    host,
                    service,
                    "PromptSubscriptionPurchaseFinished",
                    vec![
                        value,
                        Value::String(lua.create_string(&subscription_id)?),
                        Value::Boolean(false),
                    ],
                )?;
            }
            services::PendingPrompt::Bulk { player, items } => {
                let Some(value) = live_player_value(lua, host, player)? else {
                    continue;
                };
                let results = lua.create_table()?;
                results.set("RobuxSpent", 0)?;
                let rows = lua.create_table()?;
                for (index, item) in items.iter().enumerate() {
                    let row = lua.create_table()?;
                    row.set(
                        "type",
                        Value::UserData(crate::enum_api::item_value(
                            lua,
                            host,
                            "MarketplaceProductType",
                            &item.product_type,
                        )?),
                    )?;
                    row.set("id", Value::String(lua.create_string(&item.id)?))?;
                    // Nothing could be purchased: every line item reports a
                    // system error, and the prompt reports `Aborted`.
                    row.set(
                        "status",
                        crate::api::enum_value_for(lua, host, "MarketplaceItemPurchaseStatus", 2)?,
                    )?;
                    rows.raw_set(index + 1, row)?;
                }
                results.set("Items", rows)?;
                let status = crate::api::enum_value_for(
                    lua,
                    host,
                    "MarketplaceBulkPurchasePromptStatus",
                    2,
                )?;
                signal_api::fire_named(
                    lua,
                    host,
                    service,
                    "PromptBulkPurchaseFinished",
                    vec![value, status, Value::Table(results)],
                )?;
            }
            // Cancelling a subscription and buying a VIP server have no
            // documented close event; the prompt simply ends unpurchased.
            services::PendingPrompt::CancelSubscription { .. }
            | services::PendingPrompt::VipServer { .. } => {}
        }
    }
    Ok(())
}

/// The Lua value of a player that is still in the tree.
fn live_player_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    player: rbx_variant::Ref,
) -> Result<Option<Value>, ScriptError> {
    let Some(instance) = host.borrow().instance(player) else {
        return Ok(None);
    };
    Ok(Some(Value::UserData(instance_api::instance_value(
        lua, host, &instance,
    )?)))
}

/// Disconnects subscriptions whose host connection is no longer live.
fn prune_subscriptions(host: &Rc<RefCell<HostState>>, provider: &Rc<dyn MessagingProvider>) {
    let dead: Vec<u64> = {
        let state = host.borrow();
        state
            .service_host
            .subscriptions
            .iter()
            .filter(|(_, subscription)| {
                !state
                    .connection_records
                    .get(&subscription.connection)
                    .is_some_and(|record| record.live)
            })
            .map(|(id, _)| *id)
            .collect()
    };
    for id in dead {
        provider.disconnect(id);
        let mut state = host.borrow_mut();
        if let Some(subscription) = state.service_host.subscriptions.remove(&id) {
            state
                .service_host
                .subscription_connections
                .remove(&subscription.connection);
        }
    }
}

/// Starts one script thread per delivered message.
fn deliver_messages(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    provider: &Rc<dyn MessagingProvider>,
    deliveries: Vec<MessageDelivery>,
) -> Result<(), ScriptError> {
    for delivery in deliveries {
        let subscription = {
            let state = host.borrow();
            let Some(subscription) = state.service_host.subscriptions.get(&delivery.subscription)
            else {
                provider.disconnect(delivery.subscription);
                continue;
            };
            let live = state
                .connection_records
                .get(&subscription.connection)
                .is_some_and(|record| record.live);
            if !live {
                Some((
                    subscription.callback.clone(),
                    subscription.script,
                    false,
                    None,
                ))
            } else {
                Some((
                    subscription.callback.clone(),
                    subscription.script,
                    true,
                    Some(subscription.connection),
                ))
            }
        };
        let Some((callback, script, live, connection)) = subscription else {
            continue;
        };
        if !live {
            provider.disconnect(delivery.subscription);
            host.borrow_mut()
                .service_host
                .subscriptions
                .remove(&delivery.subscription);
            if let Some(connection) = connection {
                host.borrow_mut()
                    .service_host
                    .subscription_connections
                    .remove(&connection);
            }
            continue;
        }
        let data = services::service_to_lua(lua, &delivery.data)?;
        let envelope = lua.create_table()?;
        envelope.set("Data", data)?;
        envelope.set("Sent", delivery.sent_seconds)?;
        let thread = host::create_function_thread(
            lua,
            host,
            vec![Value::Function(callback)],
            0,
            script,
            false,
            None,
            Vec::new(),
        )?;
        host::resume_thread(
            lua,
            host,
            thread,
            MultiValue::from_vec(vec![Value::Table(envelope)]),
            None,
        )?;
    }
    Ok(())
}

/// Runs the matching receipt handler, `ProcessReceipt`, or auto-acknowledges.
fn process_receipt(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    provider: &Rc<dyn services::MarketplaceProvider>,
    info: ServiceTable,
) -> Result<(), ScriptError> {
    let purchase_id = info
        .get_str("PurchaseId")
        .and_then(ServiceValue::as_str)
        .unwrap_or_default()
        .to_owned();
    let player = info
        .get_str("PlayerId")
        .and_then(|value| match value {
            ServiceValue::Number(value) => Some(*value as u64),
            _ => None,
        })
        .unwrap_or(0);
    let product = info
        .get_str("ProductId")
        .and_then(|value| match value {
            ServiceValue::Number(value) => Some(*value as u64),
            _ => None,
        })
        .unwrap_or(0);
    let (handler, process) = {
        let mut state = host.borrow_mut();
        let live: std::collections::HashSet<u64> = state
            .connection_records
            .iter()
            .filter(|(_, record)| record.live)
            .map(|(id, _)| *id)
            .collect();
        state
            .service_host
            .receipt_handlers
            .retain(|handler| live.contains(&handler.connection));
        let handler = state
            .service_host
            .receipt_handlers
            .iter()
            .find(|handler| {
                handler
                    .products
                    .as_ref()
                    .is_none_or(|products| products.contains(&product))
            })
            .map(|handler| (handler.callback.clone(), false));
        let process = state
            .service_host
            .process_receipt
            .clone()
            .map(|callback| (callback, true));
        (handler, process)
    };
    let Some((callback, is_process)) = handler.or(process) else {
        let _ = provider.acknowledge_receipt(&purchase_id);
        return Ok(());
    };
    let table = services::service_to_lua(lua, &ServiceValue::Table(info))?;
    if let Value::Table(table) = &table
        && let Ok(currency) = enum_api::item_value(lua, host, "CurrencyType", "Robux")
    {
        let _ = table.set("CurrencyType", Value::UserData(currency));
    }
    let returns = match callback.call::<mlua::MultiValue>((table,)) {
        Ok(returns) => returns.into_iter().collect::<Vec<Value>>(),
        Err(error) => {
            report_receipt_error(lua, host, &error_text(&error));
            return Ok(());
        }
    };
    let result = returns.first().cloned();
    let decision = result.as_ref().and_then(|value| match value {
        Value::UserData(userdata) => userdata
            .borrow::<crate::enum_api::EnumItemData>()
            .ok()
            .map(|item| (item.enum_name.clone(), item.item_name.clone())),
        _ => None,
    });
    match (is_process, decision) {
        (true, Some((enum_name, item_name)))
            if enum_name == "ProductPurchaseDecision" && item_name == "PurchaseGranted" =>
        {
            let _ = provider.acknowledge_receipt(&purchase_id);
        }
        (true, Some((enum_name, item_name)))
            if enum_name == "ProductPurchaseDecision" && item_name == "NotProcessedYet" => {}
        (false, Some((enum_name, item_name)))
            if enum_name == "ReceiptDecision" && item_name == "Processed" =>
        {
            let _ = provider.acknowledge_receipt(&purchase_id);
        }
        (false, Some((enum_name, item_name)))
            if enum_name == "ReceiptDecision" && item_name == "NotProcessedYet" => {}
        (true, _) => report_receipt_error(
            lua,
            host,
            "ProcessReceipt: must return Enum.ProductPurchaseDecision",
        ),
        (false, _) => report_receipt_error(
            lua,
            host,
            "ProcessReceipt: must return Enum.ReceiptDecision",
        ),
    }
    let _ = player;
    Ok(())
}

fn report_receipt_error(lua: &Lua, host: &Rc<RefCell<HostState>>, message: &str) {
    let Ok(error) = lua.create_string(message) else {
        return;
    };
    host::report_uncaught(
        lua,
        host,
        None,
        Value::String(error),
        String::from("stack traceback:\n\t[C]: in ?"),
        true,
    );
}

/// Fires the `*Finished` signals for resolved prompts.
fn fire_marketplace_events(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    provider: &Rc<dyn services::MarketplaceProvider>,
    events: Vec<ServiceEvent>,
) -> Result<(), ScriptError> {
    for event in events {
        if let ServiceEvent::ReceiptCreated { info } = event {
            process_receipt(lua, host, provider, info)?;
            continue;
        }
        let ServiceEvent::PromptFinished {
            kind,
            player,
            item,
            success,
        } = event
        else {
            continue;
        };
        let Some(service) = service_instance(host, "MarketplaceService") else {
            continue;
        };
        let (name, args) = match kind {
            PromptEventKind::Product => {
                let args = vec![
                    Value::Number(player as f64),
                    Value::Number(item as f64),
                    Value::Boolean(success),
                ];
                ("PromptProductPurchaseFinished", args)
            }
            PromptEventKind::GamePass => (
                "PromptGamePassPurchaseFinished",
                vec![
                    player_value(lua, host, player)?,
                    Value::Number(item as f64),
                    Value::Boolean(success),
                ],
            ),
            PromptEventKind::Asset => (
                "PromptPurchaseFinished",
                vec![
                    player_value(lua, host, player)?,
                    Value::Number(item as f64),
                    Value::Boolean(success),
                ],
            ),
            PromptEventKind::Bundle => (
                "PromptBundlePurchaseFinished",
                vec![
                    player_value(lua, host, player)?,
                    Value::Number(item as f64),
                    Value::Boolean(success),
                ],
            ),
        };
        signal_api::fire_named(lua, host, service, name, args)?;
    }
    Ok(())
}

/// Resumes every parked service call whose wait condition is now met.
pub(crate) fn resume_waits(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let now = runtime(host).map_or(0, |runtime| runtime.now_ms());
    let waits = std::mem::take(&mut host.borrow_mut().service_host.waits);
    let mut keep = Vec::new();
    for wait in waits {
        let finished = host
            .borrow()
            .threads
            .get(&wait.thread)
            .is_none_or(|thread| thread.finished || thread.cancelled);
        if finished {
            continue;
        }
        let ticket_ready = wait
            .ticket
            .as_ref()
            .is_none_or(|ticket| ticket.is_complete());
        let due_ready = wait.due_ms.is_none_or(|due| due <= now);
        if !ticket_ready || !due_ready {
            keep.push(wait);
            continue;
        }
        match execute_retry(lua, host, wait.retry.clone()) {
            Ok(RetryStep::Done(values)) => {
                let value = services::pack(lua, values)?;
                host::resume_thread(
                    lua,
                    host,
                    wait.thread,
                    MultiValue::from_vec(vec![value]),
                    None,
                )?;
            }
            Ok(RetryStep::Fail(error)) => {
                let value = services::pack_error(lua, &error)?;
                host::resume_thread(
                    lua,
                    host,
                    wait.thread,
                    MultiValue::from_vec(vec![value]),
                    None,
                )?;
            }
            Ok(RetryStep::Requeue(ticket)) => keep.push(ServiceWait {
                thread: wait.thread,
                ticket: Some(ticket),
                due_ms: None,
                retry: wait.retry,
            }),
            Ok(RetryStep::Poll(due)) => keep.push(ServiceWait {
                thread: wait.thread,
                ticket: None,
                due_ms: Some(due),
                retry: wait.retry,
            }),
            Err(error) => {
                let value =
                    services::pack_error(lua, &ServiceError::new(callback_message(&error)))?;
                host::resume_thread(
                    lua,
                    host,
                    wait.thread,
                    MultiValue::from_vec(vec![value]),
                    None,
                )?;
            }
        }
        host::drain_workpoint(lua, host)?;
    }
    host.borrow_mut().service_host.waits.extend(keep);
    Ok(())
}

/// One retry outcome.
enum RetryStep {
    /// Resume the thread with these return values.
    Done(Vec<Value>),
    /// Resume the thread with this script error.
    Fail(ServiceError),
    /// The request queued again.
    Requeue(ServiceTicket),
    /// Poll again at this service time.
    Poll(i64),
}

/// Re-runs one parked service call with the paid charge.
fn execute_retry(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    retry: Retry,
) -> mlua::Result<RetryStep> {
    let provider = datastore(host);
    let now = now_ms(host)?;
    match retry {
        Retry::Get {
            ordered,
            name,
            scope,
            all_scopes,
            key,
            use_cache,
        } => {
            let provider = provider?;
            match provider.get(
                ordered,
                &name,
                &scope,
                all_scopes,
                &key,
                use_cache,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(value)) => {
                    Ok(RetryStep::Done(read_values(lua, host, value)?))
                }
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::Set {
            ordered,
            name,
            scope,
            all_scopes,
            key,
            value,
            user_ids,
            metadata,
        } => {
            let provider = provider?;
            match provider.set(
                ordered,
                &name,
                &scope,
                all_scopes,
                &key,
                &value,
                &user_ids,
                &metadata,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(version)) => {
                    let value = match version {
                        Some(version) => Value::String(lua.create_string(&version)?),
                        None => Value::Nil,
                    };
                    Ok(RetryStep::Done(vec![value]))
                }
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::Increment {
            ordered,
            name,
            scope,
            all_scopes,
            key,
            delta,
            user_ids,
            metadata,
        } => {
            let provider = provider?;
            match provider.increment(
                ordered,
                &name,
                &scope,
                all_scopes,
                &key,
                delta,
                &user_ids,
                &metadata,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(value)) => {
                    Ok(RetryStep::Done(vec![Value::Number(value)]))
                }
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::Remove {
            ordered,
            name,
            scope,
            all_scopes,
            key,
        } => {
            let provider = provider?;
            match provider.remove(
                ordered,
                &name,
                &scope,
                all_scopes,
                &key,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(value)) => {
                    Ok(RetryStep::Done(read_values(lua, host, value)?))
                }
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::Update {
            ordered,
            name,
            scope,
            all_scopes,
            key,
            callback,
        } => {
            let provider = provider?;
            let lua_clone = lua.clone();
            let host_clone = Rc::clone(host);
            let mut transform = |value: Option<&ServiceValue>,
                                 info: Option<&KeyInfo>|
             -> Result<ServiceUpdateDecision, ServiceError> {
                retry_update_callback(&lua_clone, &host_clone, &callback, value, info)
            };
            match provider.update(
                ordered,
                &name,
                &scope,
                all_scopes,
                &key,
                &mut transform,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(outcome)) => {
                    Ok(RetryStep::Done(update_values(lua, host, outcome)?))
                }
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::GetVersion {
            name,
            scope,
            all_scopes,
            key,
            version,
        } => {
            let provider = provider?;
            match provider.get_version(
                &name,
                &scope,
                all_scopes,
                &key,
                &version,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(value)) => {
                    Ok(RetryStep::Done(read_values(lua, host, value)?))
                }
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::GetVersionAtTime {
            name,
            scope,
            all_scopes,
            key,
            timestamp,
        } => {
            let provider = provider?;
            match provider.get_version_at_time(
                &name,
                &scope,
                all_scopes,
                &key,
                timestamp,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(value)) => {
                    Ok(RetryStep::Done(read_values(lua, host, value)?))
                }
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::RemoveVersion {
            name,
            scope,
            all_scopes,
            key,
            version,
        } => {
            let provider = provider?;
            match provider.remove_version(
                &name,
                &scope,
                all_scopes,
                &key,
                &version,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(())) => Ok(RetryStep::Done(Vec::new())),
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::ListKeys {
            name,
            scope,
            all_scopes,
            prefix,
            page_size,
            cursor,
            exclude_deleted,
        } => {
            let provider = provider?;
            match provider.list_keys(
                &name,
                &scope,
                all_scopes,
                &prefix,
                page_size,
                cursor.as_deref(),
                exclude_deleted,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(pages)) => Ok(RetryStep::Done(vec![page_value(
                    lua,
                    host,
                    "DataStoreKeyPages",
                    &pages,
                )?])),
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::ListVersions {
            name,
            scope,
            all_scopes,
            key,
            ascending,
            min_date,
            max_date,
            page_size,
        } => {
            let provider = provider?;
            match provider.list_versions(
                &name,
                &scope,
                all_scopes,
                &key,
                ascending,
                min_date,
                max_date,
                page_size,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(pages)) => Ok(RetryStep::Done(vec![page_value(
                    lua,
                    host,
                    "DataStoreVersionPages",
                    &pages,
                )?])),
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::ListStores {
            prefix,
            page_size,
            cursor,
        } => {
            let provider = provider?;
            match provider.list_stores(
                &prefix,
                page_size,
                cursor.as_deref(),
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(pages)) => Ok(RetryStep::Done(vec![page_value(
                    lua,
                    host,
                    "DataStoreListingPages",
                    &pages,
                )?])),
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::GetSorted {
            name,
            scope,
            ascending,
            page_size,
            min_value,
            max_value,
        } => {
            let provider = provider?;
            match provider.get_sorted(
                &name,
                &scope,
                ascending,
                page_size,
                min_value,
                max_value,
                ServiceCharge::Paid,
                now,
            ) {
                Ok(ServiceCallResult::Ready(pages)) => Ok(RetryStep::Done(vec![page_value(
                    lua,
                    host,
                    "DataStorePages",
                    &pages,
                )?])),
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::BatchGet { name, scope, keys } => {
            let provider = provider?;
            match provider.batch_get(&name, &scope, &keys, ServiceCharge::Paid, now) {
                Ok(ServiceCallResult::Ready(table)) => {
                    Ok(RetryStep::Done(vec![services::service_to_lua(
                        lua,
                        &ServiceValue::Table(table),
                    )?]))
                }
                Ok(ServiceCallResult::Queued(ticket)) => Ok(RetryStep::Requeue(ticket)),
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
        Retry::QueueRead {
            name,
            visibility_ms,
            count,
            all_or_nothing,
            deadline_ms,
        } => {
            let provider = memorystore(host)?;
            match provider.queue_read(
                &name,
                visibility_ms,
                count,
                all_or_nothing,
                0.0,
                deadline_ms,
                now,
            ) {
                Ok(read) => match read.next_poll_ms {
                    Some(due) => Ok(RetryStep::Poll(due)),
                    None => {
                        let values = values_table(lua, &read.values)?;
                        Ok(RetryStep::Done(vec![
                            values,
                            Value::String(lua.create_string(&read.id)?),
                        ]))
                    }
                },
                Err(error) => Ok(RetryStep::Fail(error)),
            }
        }
    }
}

/// Runs one DataStore update callback from a retried call.
fn retry_update_callback(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    callback: &Function,
    value: Option<&ServiceValue>,
    info: Option<&KeyInfo>,
) -> Result<ServiceUpdateDecision, ServiceError> {
    let value = match value {
        Some(value) => services::service_to_lua(lua, value)
            .map_err(|error| ServiceError::new(callback_message(&error)))?,
        None => Value::Nil,
    };
    let info = match info {
        Some(info) => services::key_info_value(lua, host, info)
            .map_err(|error| ServiceError::new(callback_message(&error)))?,
        None => Value::Nil,
    };
    let returns = callback
        .call::<mlua::MultiValue>((value, info))
        .map_err(|error| {
            if is_yield_error(&error) {
                ServiceError::new("104: UpdateAsync callback cannot yield.")
            } else {
                ServiceError::new(strip_error_location(&error_text(&error)))
            }
        })?;
    update_decision(host, returns)
}

/// Runs the shutdown sequence.
pub(crate) fn shutdown(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    reason: u32,
) -> Result<(), ScriptError> {
    let mut bindings = {
        let mut state = host.borrow_mut();
        if state.service_host.closing || state.service_host.closed {
            return Ok(());
        }
        state.service_host.closing = true;
        state.service_host.close_reason = reason;
        std::mem::take(&mut state.service_host.bindings)
    };
    if bindings.is_empty() {
        let _ = bindings;
        finish_shutdown(lua, host)?;
        return Ok(());
    }
    let close_reason = enum_api::item_value(lua, host, "CloseReason", close_reason_name(reason))
        .map(Value::UserData)
        .unwrap_or(Value::Nil);
    let mut threads = Vec::new();
    // Start every callback in registration order.
    for entry in bindings.drain(..) {
        let args = if entry.takes_reason {
            vec![close_reason.clone()]
        } else {
            Vec::new()
        };
        let thread = host::create_function_thread(
            lua,
            host,
            vec![Value::Function(entry.callback)],
            0,
            None,
            false,
            None,
            Vec::new(),
        )?;
        host::resume_thread(lua, host, thread, MultiValue::from_vec(args), None)?;
        threads.push(thread);
    }
    let timeout_ms = runtime(host).map_or(30_000, |runtime| runtime.shutdown_timeout_ms());
    let start = host.borrow().time;
    let deadline = start + (timeout_ms.max(0) as f64) / 1000.0;
    loop {
        threads.retain(|thread| {
            host.borrow()
                .threads
                .get(thread)
                .is_some_and(|record| !record.finished && !record.cancelled)
        });
        if threads.is_empty() {
            break;
        }
        let now = host.borrow().time;
        if now >= deadline {
            break;
        }
        let step = 1.0 / 60.0;
        let next = (now + step).min(deadline);
        host.borrow_mut().time = next;
        let elapsed = (next * 1000.0).round() as i64;
        if let Some(runtime) = runtime(host) {
            runtime.set_elapsed_ms(elapsed);
        }
        resume_waits(lua, host)?;
        host::resume_due_timers(lua, host, true)?;
        host::drain_workpoint(lua, host)?;
        for thread in &threads {
            let _ = thread;
        }
    }
    threads.retain(|thread| {
        host.borrow()
            .threads
            .get(thread)
            .is_some_and(|record| !record.finished && !record.cancelled)
    });
    if !threads.is_empty() {
        host.borrow_mut().service_host.timed_out = true;
        for thread in threads {
            host::kill_thread(lua, host, thread)?;
        }
    }
    finish_shutdown(lua, host)
}

fn close_reason_name(reason: u32) -> &'static str {
    match reason {
        1 => "RobloxMaintenance",
        2 => "DeveloperShutdown",
        3 => "DeveloperUpdate",
        4 => "ServerEmpty",
        5 => "OutOfMemory",
        6 => "Moderation",
        _ => "Unknown",
    }
}

/// Fires `PlayerRemoving` and stops scripts after the close wait.
fn finish_shutdown(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    if let Some(players) = service_instance(host, "Players") {
        let player_refs: Vec<Ref> = host
            .borrow()
            .instance(players)
            .map(|players| {
                players
                    .children()
                    .into_iter()
                    .filter(|child| child.class_name() == "Player")
                    .map(|child| child.referent())
                    .collect()
            })
            .unwrap_or_default();
        for player in player_refs {
            let instance = host.borrow().instance(player);
            if let Some(instance) = instance {
                if let Ok(value) = instance_api::instance_value(lua, host, &instance) {
                    let _ = signal_api::fire_named(
                        lua,
                        host,
                        players,
                        "PlayerRemoving",
                        vec![Value::UserData(value)],
                    );
                }
                let _ = instance.destroy();
            }
        }
    }
    if let Some(runtime) = runtime(host)
        && let Some(provider) = runtime.messaging()
        && provider.active_subscriptions() > 0
    {
        let _ = provider.persist_cursors();
    }
    let scripts: Vec<u64> = {
        let state = host.borrow();
        state
            .script_states
            .values()
            .filter_map(|runtime| runtime.thread)
            .collect()
    };
    for thread in scripts {
        host::kill_thread(lua, host, thread)?;
    }
    {
        let mut state = host.borrow_mut();
        for record in state.connection_records.values_mut() {
            record.live = false;
        }
        state.connections.clear();
        state.service_host.closed = true;
        state.service_host.closing = true;
    }
    let _ = host::drain_workpoint(lua, host);
    Ok(())
}

/// Reads a MemoryStore structure name and creates or reuses its object.
fn begin_get_queue(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let name = arg_utf8("GetQueue", 1, &at(&values, 0))?;
    let timeout = match at(&values, 1) {
        Value::Nil => None,
        value => Some(arg_number("GetQueue", 2, &value)?),
    };
    let provider = memorystore(host)?;
    let visibility = provider.open_queue(&name, timeout).map_err(runtime_error)?;
    let key = (name.clone(), visibility);
    if let Some(referent) = host.borrow().service_host.queues.get(&key).copied()
        && let Some(instance) = host.borrow().instance(referent)
    {
        let value = instance_api::instance_value(lua, host, &instance)?;
        return services::pack(lua, [Value::UserData(value)]);
    }
    let dom = host.borrow().dom.clone();
    let instance = dom
        .create_for_load("MemoryStoreQueue")
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    instance
        .set_name(&name)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    let referent = instance.referent();
    {
        let mut state = host.borrow_mut();
        state.service_host.queues.insert(key, referent);
        state
            .service_host
            .queue_identities
            .insert(referent, (name, visibility));
    }
    let value = instance_api::instance_value(lua, host, &instance)?;
    services::pack(lua, [Value::UserData(value)])
}

fn begin_get_sorted_map(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let name = arg_utf8("GetSortedMap", 1, &at(&values, 0))?;
    memorystore(host)?
        .open_sorted_map(&name)
        .map_err(runtime_error)?;
    if let Some(referent) = host.borrow().service_host.sorted_maps.get(&name).copied()
        && let Some(instance) = host.borrow().instance(referent)
    {
        let value = instance_api::instance_value(lua, host, &instance)?;
        return services::pack(lua, [Value::UserData(value)]);
    }
    let dom = host.borrow().dom.clone();
    let instance = dom
        .create_for_load("MemoryStoreSortedMap")
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    instance
        .set_name(&name)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    let referent = instance.referent();
    {
        let mut state = host.borrow_mut();
        state
            .service_host
            .sorted_maps
            .insert(name.clone(), referent);
        state.service_host.sorted_identities.insert(referent, name);
    }
    let value = instance_api::instance_value(lua, host, &instance)?;
    services::pack(lua, [Value::UserData(value)])
}

fn begin_get_hash_map(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let name = arg_utf8("GetHashMap", 1, &at(&values, 0))?;
    memorystore(host)?
        .open_hash_map(&name)
        .map_err(runtime_error)?;
    if let Some(referent) = host.borrow().service_host.hash_maps.get(&name).copied()
        && let Some(instance) = host.borrow().instance(referent)
    {
        let value = instance_api::instance_value(lua, host, &instance)?;
        return services::pack(lua, [Value::UserData(value)]);
    }
    let dom = host.borrow().dom.clone();
    let instance = dom
        .create_for_load("MemoryStoreHashMap")
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    instance
        .set_name(&name)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    let referent = instance.referent();
    {
        let mut state = host.borrow_mut();
        state.service_host.hash_maps.insert(name.clone(), referent);
        state.service_host.hash_identities.insert(referent, name);
    }
    let value = instance_api::instance_value(lua, host, &instance)?;
    services::pack(lua, [Value::UserData(value)])
}

fn queue_identity(
    host: &Rc<RefCell<HostState>>,
    instance: &Instance,
) -> mlua::Result<(String, i64)> {
    host.borrow()
        .service_host
        .queue_identities
        .get(&instance.referent())
        .cloned()
        .ok_or_else(|| mlua::Error::RuntimeError("invalid MemoryStoreQueue object".to_owned()))
}

fn sorted_identity(host: &Rc<RefCell<HostState>>, instance: &Instance) -> mlua::Result<String> {
    host.borrow()
        .service_host
        .sorted_identities
        .get(&instance.referent())
        .cloned()
        .ok_or_else(|| mlua::Error::RuntimeError("invalid MemoryStoreSortedMap object".to_owned()))
}

fn hash_identity(host: &Rc<RefCell<HostState>>, instance: &Instance) -> mlua::Result<String> {
    host.borrow()
        .service_host
        .hash_identities
        .get(&instance.referent())
        .cloned()
        .ok_or_else(|| mlua::Error::RuntimeError("invalid MemoryStoreHashMap object".to_owned()))
}

fn begin_queue_add(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let (name, visibility) = queue_identity(host, &data.instance)?;
    let value = services::lua_to_service(host, &at(&values, 0))?;
    let expiration = arg_optional_integer("AddAsync", 2, &at(&values, 1))?;
    let priority = match at(&values, 2) {
        Value::Nil => None,
        other => Some(arg_number("AddAsync", 3, &other)?),
    };
    let now = now_ms(host)?;
    memorystore(host)?
        .queue_add(&name, visibility, &value, expiration, priority, now)
        .map_err(runtime_error)?;
    let _ = lua;
    services::pack(lua, std::iter::empty())
}

fn begin_queue_read(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let (name, visibility) = queue_identity(host, &data.instance)?;
    let count = match at(&values, 0) {
        Value::Nil => 0,
        other => arg_integer("ReadAsync", 1, &other)?,
    };
    let all_or_nothing = arg_bool_default("ReadAsync", 2, &at(&values, 1), false)?;
    let wait_timeout = match at(&values, 2) {
        Value::Nil => -1.0,
        other => arg_number("ReadAsync", 3, &other)?,
    };
    let now = now_ms(host)?;
    let read = memorystore(host)?
        .queue_read(
            &name,
            visibility,
            count,
            all_or_nothing,
            wait_timeout,
            None,
            now,
        )
        .map_err(runtime_error)?;
    match read.next_poll_ms {
        Some(due) => {
            let thread = current_thread(host)?;
            host.borrow_mut().service_host.waits.push(ServiceWait {
                thread,
                ticket: None,
                due_ms: Some(due),
                retry: Retry::QueueRead {
                    name,
                    visibility_ms: visibility,
                    count,
                    all_or_nothing,
                    deadline_ms: read.deadline_ms,
                },
            });
            Ok(Value::Nil)
        }
        None => {
            let values = values_table(lua, &read.values)?;
            services::pack(lua, [values, Value::String(lua.create_string(&read.id)?)])
        }
    }
}

fn begin_queue_remove(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let (name, visibility) = queue_identity(host, &data.instance)?;
    let id = arg_utf8("RemoveAsync", 1, &at(&values, 0))?;
    let now = now_ms(host)?;
    memorystore(host)?
        .queue_remove(&name, visibility, &id, now)
        .map_err(runtime_error)?;
    services::pack(lua, std::iter::empty())
}

fn begin_queue_size(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let (name, visibility) = queue_identity(host, &data.instance)?;
    let exclude = arg_bool_default("GetSizeAsync", 1, &at(&values, 0), false)?;
    let now = now_ms(host)?;
    let size = memorystore(host)?
        .queue_size(&name, visibility, exclude, now)
        .map_err(runtime_error)?;
    services::pack(lua, [Value::Number(size as f64)])
}

/// Reads a memory-store sort key argument.
fn sort_key_argument(value: &Value) -> mlua::Result<Option<MemorySortKey>> {
    match value {
        Value::Nil => Ok(None),
        Value::Integer(value) => Ok(Some(MemorySortKey::Number(*value as f64))),
        Value::Number(value) if value.is_finite() => Ok(Some(MemorySortKey::Number(*value))),
        Value::String(value) => {
            let text = String::from_utf8(value.as_bytes().to_vec()).map_err(|_| {
                mlua::Error::RuntimeError(
                    "InvalidRequest: Unable to convert sortKey to a valid number or string."
                        .to_owned(),
                )
            })?;
            Ok(Some(MemorySortKey::String(text)))
        }
        _ => Err(mlua::Error::RuntimeError(
            "InvalidRequest: Unable to convert sortKey to a valid number or string.".to_owned(),
        )),
    }
}

fn sort_key_value(lua: &Lua, key: &Option<MemorySortKey>) -> mlua::Result<Value> {
    Ok(match key {
        Some(MemorySortKey::Number(value)) => Value::Number(*value),
        Some(MemorySortKey::String(value)) => Value::String(lua.create_string(value)?),
        None => Value::Nil,
    })
}

fn begin_sorted_set(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = sorted_identity(host, &data.instance)?;
    let key = arg_utf8("SetAsync", 1, &at(&values, 0))?;
    let value = services::lua_to_service(host, &at(&values, 1))?;
    let expiration = arg_optional_integer("SetAsync", 3, &at(&values, 2))?;
    let sort_key = sort_key_argument(&at(&values, 3))?;
    let now = now_ms(host)?;
    let overwritten = memorystore(host)?
        .sorted_set(&name, &key, &value, expiration, sort_key, now)
        .map_err(runtime_error)?;
    services::pack(lua, [Value::Boolean(overwritten)])
}

fn begin_sorted_get(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = sorted_identity(host, &data.instance)?;
    let key = arg_utf8("GetAsync", 1, &at(&values, 0))?;
    let now = now_ms(host)?;
    let value = memorystore(host)?
        .sorted_get(&name, &key, now)
        .map_err(runtime_error)?;
    match value {
        Some((value, sort_key)) => services::pack(
            lua,
            [
                services::service_to_lua(lua, &value)?,
                sort_key_value(lua, &sort_key)?,
            ],
        ),
        None => services::pack(lua, [Value::Nil, Value::Nil]),
    }
}

/// Parses a MemoryStore range bound table.
fn range_bound(value: &Value) -> mlua::Result<Option<MemoryRangeBound>> {
    let Value::Table(table) = value else {
        if matches!(value, Value::Nil) {
            return Ok(None);
        }
        return Err(mlua::Error::RuntimeError(
            "InvalidRequest: invalid bound.".to_owned(),
        ));
    };
    let mut bound = MemoryRangeBound::default();
    if let Ok(Some(value)) = table.raw_get::<Option<Value>>("key") {
        match value {
            Value::Nil => {}
            Value::String(text) => {
                bound.key = Some(String::from_utf8(text.as_bytes().to_vec()).map_err(|_| {
                    mlua::Error::RuntimeError("InvalidRequest: invalid bound.".to_owned())
                })?);
            }
            _ => {
                return Err(mlua::Error::RuntimeError(
                    "InvalidRequest: invalid bound.".to_owned(),
                ));
            }
        }
    }
    if let Ok(Some(value)) = table.raw_get::<Option<Value>>("sortKey") {
        match value {
            Value::Nil => {}
            Value::Integer(value) => bound.sort_key = Some(MemorySortKey::Number(value as f64)),
            Value::Number(value) if value.is_finite() => {
                bound.sort_key = Some(MemorySortKey::Number(value))
            }
            Value::String(text) => {
                bound.sort_key = Some(MemorySortKey::String(
                    String::from_utf8(text.as_bytes().to_vec()).map_err(|_| {
                        mlua::Error::RuntimeError("InvalidRequest: invalid bound.".to_owned())
                    })?,
                ));
            }
            _ => {
                return Err(mlua::Error::RuntimeError(
                    "InvalidRequest: invalid bound.".to_owned(),
                ));
            }
        }
    }
    if bound.key.is_none() && bound.sort_key.is_none() {
        Ok(None)
    } else {
        Ok(Some(bound))
    }
}

fn begin_sorted_range(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = sorted_identity(host, &data.instance)?;
    let ascending = enum_direction(host, &at(&values, 0), "GetRangeAsync")?;
    let count = match at(&values, 1) {
        Value::Nil => 0,
        other => arg_integer("GetRangeAsync", 2, &other)?,
    };
    if count < 1 {
        return Err(runtime_error(ServiceError::new(
            "InvalidRequest: count must be between 1 and 200.",
        )));
    }
    let lower = range_bound(&at(&values, 2))?;
    let upper = range_bound(&at(&values, 3))?;
    let now = now_ms(host)?;
    let entries = memorystore(host)?
        .sorted_range(&name, ascending, count as usize, lower, upper, now)
        .map_err(runtime_error)?;
    let table = lua.create_table()?;
    for (index, entry) in entries.iter().enumerate() {
        let row = lua.create_table()?;
        row.set("key", lua.create_string(&entry.key)?)?;
        row.set("value", services::service_to_lua(lua, &entry.value)?)?;
        row.set("sortKey", sort_key_value(lua, &entry.sort_key)?)?;
        table.set(index + 1, row)?;
    }
    services::pack(lua, [Value::Table(table)])
}

fn begin_sorted_update(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = sorted_identity(host, &data.instance)?;
    let key = arg_utf8("UpdateAsync", 1, &at(&values, 0))?;
    let callback = match at(&values, 1) {
        Value::Function(callback) => callback,
        other => return Err(type_error("UpdateAsync", 2, "function", &other)),
    };
    let expiration = arg_optional_integer("UpdateAsync", 3, &at(&values, 2))?;
    let now = now_ms(host)?;
    let lua_clone = lua.clone();
    let host_clone = Rc::clone(host);
    let mut transform = |value: Option<&ServiceValue>,
                         sort_key: Option<&MemorySortKey>|
     -> Result<MemoryUpdateDecision, ServiceError> {
        let value = match value {
            Some(value) => services::service_to_lua(&lua_clone, value)
                .map_err(|error| ServiceError::new(callback_message(&error)))?,
            None => Value::Nil,
        };
        let sort_key = sort_key_value(&lua_clone, &sort_key.cloned())
            .map_err(|error| ServiceError::new(callback_message(&error)))?;
        let returns = callback
            .call::<mlua::MultiValue>((value, sort_key))
            .map_err(|_| {
                ServiceError::new(
                    "TransformCallbackFailed: Failed to invoke transformation callback function.",
                )
            })?;
        let returns: Vec<Value> = returns.into_iter().collect();
        let value = returns.first().cloned().unwrap_or(Value::Nil);
        if matches!(value, Value::Nil) {
            return Ok(MemoryUpdateDecision::Cancel);
        }
        let value = services::lua_to_service(&host_clone, &value)
            .map_err(|error| ServiceError::new(callback_message(&error)))?;
        let sort_key = sort_key_from_lua(returns.get(1).unwrap_or(&Value::Nil))
            .map_err(|error| ServiceError::new(callback_message(&error)))?;
        Ok(MemoryUpdateDecision::Write { value, sort_key })
    };
    let outcome = memorystore(host)?
        .sorted_update(&name, &key, expiration, &mut transform, now)
        .map_err(runtime_error)?;
    match outcome {
        MemorySortedUpdate::Written { value, sort_key } => services::pack(
            lua,
            [
                services::service_to_lua(lua, &value)?,
                sort_key_value(lua, &sort_key)?,
            ],
        ),
        MemorySortedUpdate::Cancelled => services::pack(lua, [Value::Nil, Value::Nil]),
    }
}

fn sort_key_from_lua(value: &Value) -> mlua::Result<Option<MemorySortKey>> {
    sort_key_argument(value)
}

fn begin_sorted_remove(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = sorted_identity(host, &data.instance)?;
    let key = arg_utf8("RemoveAsync", 1, &at(&values, 0))?;
    let now = now_ms(host)?;
    memorystore(host)?
        .sorted_remove(&name, &key, now)
        .map_err(runtime_error)?;
    services::pack(lua, std::iter::empty())
}

fn begin_sorted_size(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    _values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = sorted_identity(host, &data.instance)?;
    let now = now_ms(host)?;
    let size = memorystore(host)?
        .sorted_size(&name, now)
        .map_err(runtime_error)?;
    services::pack(lua, [Value::Number(size as f64)])
}

fn begin_hash_set(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = hash_identity(host, &data.instance)?;
    let key = arg_utf8("SetAsync", 1, &at(&values, 0))?;
    let value = services::lua_to_service(host, &at(&values, 1))?;
    let expiration = arg_optional_integer("SetAsync", 3, &at(&values, 2))?.unwrap_or(0);
    let now = now_ms(host)?;
    let overwritten = memorystore(host)?
        .hash_set(&name, &key, &value, expiration, now)
        .map_err(runtime_error)?;
    services::pack(lua, [Value::Boolean(overwritten)])
}

fn begin_hash_get(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = hash_identity(host, &data.instance)?;
    let key = arg_utf8("GetAsync", 1, &at(&values, 0))?;
    let now = now_ms(host)?;
    let value = memorystore(host)?
        .hash_get(&name, &key, now)
        .map_err(runtime_error)?;
    match value {
        Some(value) => services::pack(lua, [services::service_to_lua(lua, &value)?]),
        None => services::pack(lua, [Value::Nil]),
    }
}

fn begin_hash_update(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = hash_identity(host, &data.instance)?;
    let key = arg_utf8("UpdateAsync", 1, &at(&values, 0))?;
    let callback = match at(&values, 1) {
        Value::Function(callback) => callback,
        other => return Err(type_error("UpdateAsync", 2, "function", &other)),
    };
    let expiration = arg_optional_integer("UpdateAsync", 3, &at(&values, 2))?.unwrap_or(0);
    let now = now_ms(host)?;
    let lua_clone = lua.clone();
    let host_clone = Rc::clone(host);
    let mut transform =
        |value: Option<&ServiceValue>| -> Result<MemoryUpdateDecision, ServiceError> {
            let value = match value {
                Some(value) => services::service_to_lua(&lua_clone, value)
                    .map_err(|error| ServiceError::new(callback_message(&error)))?,
                None => Value::Nil,
            };
            let returns = callback.call::<mlua::MultiValue>((value,)).map_err(|_| {
                ServiceError::new(
                    "TransformCallbackFailed: Failed to invoke transformation callback function.",
                )
            })?;
            let returns: Vec<Value> = returns.into_iter().collect();
            let value = returns.first().cloned().unwrap_or(Value::Nil);
            if matches!(value, Value::Nil) {
                return Ok(MemoryUpdateDecision::Cancel);
            }
            let value = services::lua_to_service(&host_clone, &value)
                .map_err(|error| ServiceError::new(callback_message(&error)))?;
            Ok(MemoryUpdateDecision::Write {
                value,
                sort_key: None,
            })
        };
    let outcome = memorystore(host)?
        .hash_update(&name, &key, expiration, &mut transform, now)
        .map_err(runtime_error)?;
    match outcome {
        MemoryHashMapUpdate::Written(value) => {
            services::pack(lua, [services::service_to_lua(lua, &value)?])
        }
        MemoryHashMapUpdate::Cancelled => services::pack(lua, [Value::Nil]),
    }
}

fn begin_hash_remove(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = hash_identity(host, &data.instance)?;
    let key = arg_utf8("RemoveAsync", 1, &at(&values, 0))?;
    let now = now_ms(host)?;
    memorystore(host)?
        .hash_remove(&name, &key, now)
        .map_err(runtime_error)?;
    services::pack(lua, std::iter::empty())
}

fn begin_hash_list(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let name = hash_identity(host, &data.instance)?;
    let count = match at(&values, 0) {
        Value::Nil => 0,
        other => arg_integer("ListItemsAsync", 1, &other)?,
    };
    let now = now_ms(host)?;
    let pages = memorystore(host)?
        .hash_list(&name, count.max(0) as usize, now)
        .map_err(runtime_error)?;
    page_pack(lua, host, "MemoryStoreHashMapPages", &pages)
}

fn begin_publish(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let topic = arg_utf8("PublishAsync", 1, &at(&values, 0))?;
    let message = services::lua_to_service(host, &at(&values, 1))?;
    let now = now_ms(host)?;
    messaging(host)?
        .publish(&topic, &message, now)
        .map_err(runtime_error)?;
    let _ = lua;
    services::pack(lua, std::iter::empty())
}

fn begin_subscribe(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let topic = arg_utf8("SubscribeAsync", 1, &at(&values, 0))?;
    let callback = match at(&values, 1) {
        Value::Function(callback) => callback,
        other => return Err(type_error("SubscribeAsync", 2, "function", &other)),
    };
    let now = now_ms(host)?;
    let provider = messaging(host)?;
    let subscription = provider.subscribe(&topic, now).map_err(runtime_error)?;
    let (script, core) = {
        let state = host.borrow();
        (state.current_script(), state.is_core_script_current())
    };
    let connection = {
        let mut state = host.borrow_mut();
        let connection = state.next_connection;
        state.next_connection += 1;
        let signal = HostSignal::Object {
            domain: SUBSCRIPTION_DOMAIN,
            id: subscription,
            name: "Message".to_owned(),
        };
        state
            .connections
            .entry(signal.clone())
            .or_default()
            .push(connection);
        state.connection_records.insert(
            connection,
            ConnectionRecord {
                signal,
                handler: ConnectionHandler::Function(callback.clone()),
                once: false,
                live: true,
                script,
                core,
            },
        );
        state.service_host.subscriptions.insert(
            subscription,
            Subscription {
                connection,
                callback,
                script,
            },
        );
        state
            .service_host
            .subscription_connections
            .insert(connection, subscription);
        connection
    };
    let userdata = lua.create_userdata(signal_api::ConnectionData {
        id: connection,
        host: Rc::clone(host),
    })?;
    services::pack(lua, [Value::UserData(userdata)])
}

fn begin_json_encode(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let value = services::lua_to_service(host, &at(&values, 0))?;
    let value = to_service_json_value(&value);
    let text = rbx_services::json::encode(&value)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    services::pack(lua, [Value::String(lua.create_string(&text)?)])
}

/// Converts the script host's service value into the canonical JSON model.
fn to_service_json_value(value: &ServiceValue) -> rbx_services::Value {
    match value {
        ServiceValue::Null => rbx_services::Value::Null,
        ServiceValue::Bool(value) => rbx_services::Value::Bool(*value),
        ServiceValue::Number(value) => rbx_services::Value::Number(*value),
        ServiceValue::String(bytes) => rbx_services::Value::String(bytes.clone()),
        ServiceValue::Buffer(bytes) => rbx_services::Value::Buffer(bytes.clone()),
        ServiceValue::Table(table) => {
            let mut converted = rbx_services::Table::new();
            for (key, value) in table.entries() {
                let key = match key {
                    ServiceKey::Number(number) => rbx_services::TableKey::number(*number),
                    ServiceKey::String(bytes) => rbx_services::TableKey::String(bytes.clone()),
                    ServiceKey::Unsupported => rbx_services::TableKey::Unsupported,
                };
                converted.insert(key, to_service_json_value(value));
            }
            rbx_services::Value::Table(converted)
        }
        ServiceValue::Cyclic => rbx_services::Value::Cyclic,
        ServiceValue::Unsupported(kind) => rbx_services::Value::Unsupported(match kind {
            services::ServiceUnsupported::Function => rbx_services::UnsupportedType::Function,
            services::ServiceUnsupported::Thread => rbx_services::UnsupportedType::Thread,
            services::ServiceUnsupported::Userdata => rbx_services::UnsupportedType::Userdata,
            services::ServiceUnsupported::Instance => rbx_services::UnsupportedType::Instance,
            services::ServiceUnsupported::EnumItem => rbx_services::UnsupportedType::EnumItem,
            services::ServiceUnsupported::Signal => rbx_services::UnsupportedType::Signal,
            services::ServiceUnsupported::Connection => rbx_services::UnsupportedType::Connection,
            services::ServiceUnsupported::Secret => rbx_services::UnsupportedType::Secret,
        }),
    }
}

/// Converts the canonical JSON model back into a script host service value.
fn from_service_json_value(value: rbx_services::Value) -> ServiceValue {
    match value {
        rbx_services::Value::Null => ServiceValue::Null,
        rbx_services::Value::Bool(value) => ServiceValue::Bool(value),
        rbx_services::Value::Number(value) => ServiceValue::Number(value),
        rbx_services::Value::String(bytes) => ServiceValue::String(bytes),
        rbx_services::Value::Buffer(bytes) => ServiceValue::Buffer(bytes),
        rbx_services::Value::Table(table) => {
            let entries = table
                .entries()
                .map(|(key, value)| {
                    let key = match key {
                        rbx_services::TableKey::Number(number) => ServiceKey::number(*number),
                        rbx_services::TableKey::String(bytes) => ServiceKey::String(bytes.clone()),
                        rbx_services::TableKey::Unsupported => ServiceKey::Unsupported,
                    };
                    (key, from_service_json_value(value.clone()))
                })
                .collect::<Vec<_>>();
            ServiceValue::Table(ServiceTable::from_entries(entries))
        }
        rbx_services::Value::Cyclic => ServiceValue::Cyclic,
        rbx_services::Value::Unsupported(kind) => ServiceValue::Unsupported(match kind {
            rbx_services::UnsupportedType::Function => services::ServiceUnsupported::Function,
            rbx_services::UnsupportedType::Thread => services::ServiceUnsupported::Thread,
            rbx_services::UnsupportedType::Userdata => services::ServiceUnsupported::Userdata,
            rbx_services::UnsupportedType::Instance => services::ServiceUnsupported::Instance,
            rbx_services::UnsupportedType::EnumItem => services::ServiceUnsupported::EnumItem,
            rbx_services::UnsupportedType::Signal => services::ServiceUnsupported::Signal,
            rbx_services::UnsupportedType::Connection => services::ServiceUnsupported::Connection,
            rbx_services::UnsupportedType::Secret => services::ServiceUnsupported::Secret,
        }),
    }
}

fn begin_json_decode(
    lua: &Lua,
    _host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let bytes = arg_string("JSONDecode", 1, &at(&values, 0))?;
    let value = rbx_services::json::decode(&bytes)
        .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
    let value = from_service_json_value(value);
    services::pack(lua, [services::service_to_lua(lua, &value)?])
}

fn begin_generate_guid(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let wrap = arg_bool_default("GenerateGUID", 1, &at(&values, 0), true)?;
    let guid = generate_guid(host.borrow().time);
    let guid = if wrap { format!("{{{guid}}}") } else { guid };
    services::pack(lua, [Value::String(lua.create_string(&guid)?)])
}

fn begin_url_encode(
    lua: &Lua,
    _host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let bytes = arg_string("UrlEncode", 1, &at(&values, 0))?;
    let text = rbx_services::url_encode_bytes(&bytes);
    services::pack(lua, [Value::String(lua.create_string(&text)?)])
}

pub(crate) fn generate_guid(time: f64) -> String {
    let bits = (time * 1_000_000.0) as u128;
    let low = bits as u64;
    let high = (bits >> 64) as u64 ^ 0x5255_5354_424c_4f58;
    format!(
        "{:08x}-{:04x}-4{:03x}-a{:03x}-{:012x}",
        high as u32,
        (high >> 32) as u16,
        (high >> 48) as u16 & 0x0fff,
        (low >> 48) as u16 & 0x0fff,
        low & 0xffff_ffff_ffff
    )
}

fn is_client(host: &Rc<RefCell<HostState>>) -> bool {
    host.borrow().kind == ScriptContextKind::Client
}

/// The host state behind a service instance argument.
fn service_instance_host(this: &AnyUserData) -> mlua::Result<Rc<RefCell<HostState>>> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError("expected an Instance".to_owned()))?;
    Ok(Rc::clone(&data.host))
}

/// Reads a required string argument by position.
fn session_string(values: &[Value], index: usize, member: &'static str) -> mlua::Result<String> {
    match values.get(index) {
        Some(Value::String(text)) => text.to_str().map(|text| text.to_string()),
        _ => Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{} to '{member}' (string expected)",
            index + 1
        ))),
    }
}

/// Builds the in-memory `SessionService` methods the core scripts use.
fn session_methods(lua: &Lua) -> mlua::Result<Vec<(String, Function)>> {
    let mut methods = Vec::new();
    let get_root = lua.create_function(|_, args: MultiValue| {
        let (this, _) = split_self(args)?;
        let host = service_instance_host(&this)?;
        Ok(host.borrow().session_root.clone())
    })?;
    methods.push(("GetRootSID".to_owned(), get_root.clone()));
    methods.push(("GetSessionID".to_owned(), get_root.clone()));
    methods.push(("GetSessionId".to_owned(), get_root));
    let get_tag = lua.create_function(|_, args: MultiValue| {
        let (this, _) = split_self(args)?;
        let host = service_instance_host(&this)?;
        Ok(host.borrow().session_tag.clone())
    })?;
    methods.push(("GetSessionTag".to_owned(), get_tag));
    let set_session = lua.create_function(|_, args: MultiValue| {
        let (this, values) = split_self(args)?;
        let host = service_instance_host(&this)?;
        // `SetSession` takes a structural identifier and a tag; the app's
        // sessionization layer also passes the root session id. Accept every
        // string in the call and create a session for each, keeping any
        // metadata already recorded for it.
        let mut first = None;
        let mut state = host.borrow_mut();
        for value in &values {
            if let Value::String(text) = value
                && let Ok(text) = text.to_str()
            {
                let text = text.to_string();
                if first.is_none() {
                    first = Some(text.clone());
                }
                state.sessions.entry(text).or_default();
            }
        }
        Ok(first.unwrap_or_else(|| state.session_root.clone()))
    })?;
    methods.push(("SetSession".to_owned(), set_session.clone()));
    methods.push(("ReplaceSession".to_owned(), set_session));
    let exists = lua.create_function(|_, args: MultiValue| {
        let (this, values) = split_self(args)?;
        let host = service_instance_host(&this)?;
        let name = session_string(&values, 0, "SessionExists")?;
        Ok(host.borrow().sessions.contains_key(&name))
    })?;
    methods.push(("SessionExists".to_owned(), exists));
    let remove = lua.create_function(|_, args: MultiValue| {
        let (this, values) = split_self(args)?;
        let host = service_instance_host(&this)?;
        let name = session_string(&values, 0, "RemoveSession")?;
        host.borrow_mut().sessions.remove(&name);
        Ok(())
    })?;
    methods.push(("RemoveSession".to_owned(), remove));
    let get_meta = lua.create_function(|lua, args: MultiValue| {
        let (this, values) = split_self(args)?;
        let host = service_instance_host(&this)?;
        let name = session_string(&values, 0, "GetMetadata")?;
        let key = session_string(&values, 1, "GetMetadata")?;
        let state = host.borrow();
        let metadata = state.sessions.get(&name);
        let value = metadata.and_then(|metadata| {
            metadata
                .get(&key)
                .or_else(|| {
                    let leaf = key.rsplit('.').next().unwrap_or(&key);
                    metadata.get(leaf)
                })
                .or_else(|| {
                    // The native client stores the user id under the nested
                    // `Metadata.User.UserId` path; the app reads that path.
                    if key == "UserId" || key == "Metadata.User.UserId" || key.ends_with(".UserId")
                    {
                        metadata
                            .get("userId")
                            .or_else(|| metadata.get("userid"))
                            .or_else(|| metadata.get("UserId"))
                    } else {
                        None
                    }
                })
        });
        Ok(value
            .cloned()
            .map_or(Value::Nil, |text| match lua.create_string(&text) {
                Ok(text) => Value::String(text),
                Err(_) => Value::Nil,
            }))
    })?;
    methods.push(("GetMetadata".to_owned(), get_meta));
    let set_meta = lua.create_function(|_, args: MultiValue| {
        let (this, values) = split_self(args)?;
        let host = service_instance_host(&this)?;
        let name = session_string(&values, 0, "SetMetadata")?;
        let key = session_string(&values, 1, "SetMetadata")?;
        let value = values
            .get(2)
            .and_then(|value| value.to_string().ok())
            .unwrap_or_default();
        host.borrow_mut()
            .sessions
            .entry(name)
            .or_default()
            .insert(key, value);
        Ok(())
    })?;
    methods.push(("SetMetadata".to_owned(), set_meta));
    let remove_meta = lua.create_function(|_, args: MultiValue| {
        let (this, values) = split_self(args)?;
        let host = service_instance_host(&this)?;
        let name = session_string(&values, 0, "RemoveMetadata")?;
        let key = session_string(&values, 1, "RemoveMetadata")?;
        if let Some(metadata) = host.borrow_mut().sessions.get_mut(&name) {
            metadata.remove(&key);
        }
        Ok(())
    })?;
    methods.push(("RemoveMetadata".to_owned(), remove_meta));
    let remove_key = lua.create_function(|_, args: MultiValue| {
        let (this, values) = split_self(args)?;
        let host = service_instance_host(&this)?;
        let key = session_string(&values, 0, "RemoveSessionsWithMetadataKey")?;
        host.borrow_mut()
            .sessions
            .retain(|_, metadata| !metadata.contains_key(&key));
        Ok(())
    })?;
    methods.push(("RemoveSessionsWithMetadataKey".to_owned(), remove_key));
    let info = lua.create_function(|_, args: MultiValue| {
        let (this, _) = split_self(args)?;
        let host = service_instance_host(&this)?;
        let sessions: Vec<String> = host.borrow().sessions.keys().cloned().collect();
        Ok(format!("[{}]", sessions.join(",")))
    })?;
    methods.push(("GenerateSessionInfoString".to_owned(), info));
    Ok(methods)
}

/// `HttpService:RequestInternal(options)` as the in-experience scripts use it.
///
/// The return is an object with `Start(callback)`. When a host installed a
/// [`crate::WebApi`], the request goes through it with the client's web
/// session; otherwise `Start` reports a typed failure with an empty response.
/// The callback runs either way, which settles the promise the caller built
/// around it.
fn begin_request_internal(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let Some(Value::Table(options)) = values.first() else {
        return Err(mlua::Error::RuntimeError(
            "invalid argument #1 to 'RequestInternal' (table expected)".to_owned(),
        ));
    };
    let url = options.get::<Option<String>>("Url")?.unwrap_or_default();
    let method = options
        .get::<Option<String>>("Method")?
        .unwrap_or_else(|| "GET".to_owned())
        .to_ascii_uppercase();
    let mut headers = Vec::new();
    if let Some(table) = options.get::<Option<Table>>("Headers")? {
        for pair in table.pairs::<Value, Value>() {
            let (name, value) = pair?;
            let name = match name {
                Value::String(name) => name.to_str()?.to_string(),
                _ => continue,
            };
            let value = match value {
                Value::String(value) => value.to_str()?.to_string(),
                Value::Integer(value) => value.to_string(),
                Value::Number(value) => value.to_string(),
                Value::Boolean(value) => value.to_string(),
                _ => continue,
            };
            headers.push((name, value));
        }
    }
    let body = match options.get::<Option<Value>>("Body")? {
        Some(Value::String(body)) => body.as_bytes().to_vec(),
        Some(Value::Buffer(body)) => body.to_vec(),
        _ => Vec::new(),
    };
    let web_api = host.borrow().web_api.clone();
    let web_response = web_api.and_then(|api| {
        if url.is_empty() {
            return None;
        }
        let request = crate::WebRequest {
            method,
            url: url.clone(),
            headers,
            body,
        };
        Some(
            api.request(request)
                .unwrap_or_else(crate::WebResponse::failure),
        )
    });
    let offline = crate::textchat::offline_http_response(&url);
    let web_response = match offline {
        Some(body) => {
            let mut headers = std::collections::BTreeMap::new();
            headers.insert("content-type".to_owned(), "application/json".to_owned());
            Some(crate::WebResponse {
                success: true,
                status: 200,
                status_message: "OK".to_owned(),
                headers,
                body: body.into_bytes(),
            })
        }
        None => web_response,
    };
    let enabled = runtime(host)
        .and_then(|runtime| runtime.http())
        .is_some_and(|http| http.http_enabled());
    let message = match &web_response {
        Some(response) => response.status_message.clone(),
        None if url.is_empty() => {
            "HttpService: RequestInternal requires an options table with Url".to_owned()
        }
        None if enabled => "HttpService: RequestInternal is not available in this host".to_owned(),
        None => "Http requests are not enabled".to_owned(),
    };
    let headers = lua.create_table()?;
    let response = lua.create_table()?;
    // `RequestInternal` reports whether a response arrived, not whether its
    // status is 2xx: the app's network layer reads `StatusCode` itself and
    // retries transport failures. Reporting a 401 as a failed exchange made
    // every unauthenticated request retry forever.
    let completed = web_response
        .as_ref()
        .is_some_and(|response| response.status != 0);
    let response_success = web_response
        .as_ref()
        .is_some_and(|response| response.success);
    let status = web_response.as_ref().map_or(0, |response| response.status);
    let mut body_bytes = web_response
        .as_ref()
        .map(|response| response.body.as_slice())
        .unwrap_or_default();
    // The app's HTTP layer JSON-decodes every successful body. The web
    // attribution endpoint replies 200 with no body; give the decoder an
    // empty object so the request settles instead of rejecting.
    if response_success && body_bytes.is_empty() {
        body_bytes = b"{}";
    }
    if let Some(response) = &web_response {
        for (name, value) in &response.headers {
            headers.set(lua.create_string(name)?, lua.create_string(value)?)?;
        }
    }
    response.set("Success", response_success)?;
    response.set("StatusCode", i64::from(status))?;
    response.set("StatusMessage", message.clone())?;
    response.set("Body", lua.create_string(body_bytes)?)?;
    response.set("Headers", headers)?;
    // The engine response carries per-phase transport statistics; the app's
    // network layer reads `Stats.<phase>.Duration*` for its request counters.
    let stats = lua.create_table()?;
    for duration in [
        "DurationInQueue",
        "DurationNameLookup",
        "DurationConnect",
        "DurationSSLHandshake",
        "DurationMakeRequest",
        "DurationReceiveResponse",
        "RoundTripTime",
    ] {
        stats.set(duration, 0.0)?;
    }
    for (phase, duration) in [
        ("queued", "DurationInQueue"),
        ("nameLookup", "DurationNameLookup"),
        ("connect", "DurationConnect"),
        ("sslHandshake", "DurationSSLHandshake"),
        ("makeRequest", "DurationMakeRequest"),
        ("receiveResponse", "DurationReceiveResponse"),
    ] {
        let entry = lua.create_table()?;
        entry.set(duration, 0.0)?;
        stats.set(phase, entry)?;
    }
    response.set("Stats", stats)?;
    let request = lua.create_table()?;
    let callback_response = response.clone();
    let callback_host = Rc::clone(host);
    request.set(
        "Start",
        lua.create_function(move |_, (_this, callback): (Value, Function)| {
            // The engine request object hands the callback a response table.
            // The app's network layer reads the first value as the response
            // while older core packages read `(success, response)`; a table is
            // truthy and carries the fields, so both read the same object.
            // Delivery waits for the next frame, as the native engine never
            // calls the callback synchronously from `Start`.
            callback_host.borrow_mut().pending_web_callbacks.push_back((
                completed,
                callback_response.clone(),
                callback,
            ));
            Ok(())
        })?,
    )?;
    request.set("Cancel", lua.create_function(|_, ()| Ok(()))?)?;
    services::pack(lua, [Value::Table(request)])
}

fn begin_request_async(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let Value::Table(options) = at(&values, 0) else {
        return Err(mlua::Error::RuntimeError(
            "HttpService: request options must be a table".to_owned(),
        ));
    };
    let options = table_to_service_table(host, &options)?;
    let now = now_ms(host)?;
    let response = http(host)?
        .request(is_client(host), &options, now)
        .map_err(runtime_error)?;
    let table = response_table(lua, &response)?;
    services::pack(lua, [Value::Table(table)])
}

fn response_table(lua: &Lua, response: &HttpResponseView) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("Success", response.success)?;
    table.set("StatusCode", response.status as i64)?;
    table.set(
        "StatusMessage",
        lua.create_string(&response.status_message)?,
    )?;
    let headers = lua.create_table()?;
    for (name, value) in &response.headers {
        headers.set(lua.create_string(name)?, lua.create_string(value)?)?;
    }
    table.set("Headers", headers)?;
    table.set("Body", lua.create_string(&response.body)?)?;
    Ok(table)
}

fn headers_argument(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    method: &str,
) -> mlua::Result<ServiceTable> {
    match value {
        Value::Nil => Ok(ServiceTable::new()),
        Value::Table(table) => table_to_service_table(host, table),
        other => Err(type_error(method, 3, "table", other)),
    }
}

fn begin_get_async(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let url = arg_utf8("GetAsync", 1, &at(&values, 0))?;
    let headers = headers_argument(host, &at(&values, 2), "GetAsync")?;
    let now = now_ms(host)?;
    let body = http(host)?
        .get(is_client(host), &url, &headers, now)
        .map_err(runtime_error)?;
    services::pack(lua, [Value::String(lua.create_string(&body)?)])
}

fn content_type_header(name: &str) -> &'static str {
    match name {
        "ApplicationXml" => "application/xml",
        "ApplicationUrlEncoded" => "application/x-www-form-urlencoded",
        "TextPlain" => "text/plain",
        "TextXml" => "text/xml",
        _ => "application/json",
    }
}

fn begin_post_async(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let url = arg_utf8("PostAsync", 1, &at(&values, 0))?;
    let data = arg_string("PostAsync", 2, &at(&values, 1))?;
    let content_type = match &at(&values, 2) {
        Value::Nil => "application/json",
        value => {
            let name = enum_item_name(value, "HttpContentType", "PostAsync")?;
            content_type_header(&name)
        }
    };
    let compress = arg_bool_default("PostAsync", 4, &at(&values, 3), false)?;
    let headers = headers_argument(host, &at(&values, 4), "PostAsync")?;
    let now = now_ms(host)?;
    let body = http(host)?
        .post(
            is_client(host),
            &url,
            &data,
            content_type,
            compress,
            &headers,
            now,
        )
        .map_err(runtime_error)?;
    services::pack(lua, [Value::String(lua.create_string(&body)?)])
}

/// `TeleportService:SetTeleportGui(gui)`.
///
/// The custom loading GUI is stored for the duration of the session; the
/// local host never performs a teleport, so it is only readable by
/// `GetArrivingTeleportGui` after an arrival, which cannot occur here.
fn begin_set_teleport_gui(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    args: mlua::MultiValue,
) -> mlua::Result<Value> {
    let (_, values) = split_self(args)?;
    let gui = match at(&values, 0) {
        Value::UserData(userdata) => Some(userdata.borrow::<InstanceData>()?.instance.referent()),
        Value::Nil => None,
        other => return Err(type_error("SetTeleportGui", 1, "Instance", &other)),
    };
    host.borrow_mut().engine.teleport_gui = gui;
    services::pack(lua, std::iter::empty())
}

/// The legacy teleport family.
///
/// Every member validates its arguments and then reports the same typed
/// failure as `TeleportAsync`: the local engine runs no place server, so a
/// transfer cannot be started. The client-side settings and the loading GUI
/// remain local.
fn begin_legacy_teleport(
    _lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    member: &'static str,
    args: mlua::MultiValue,
) -> mlua::Result<Value> {
    let (_, values) = split_self(args)?;
    let place_id = arg_integer(member, 1, &at(&values, 0))?;
    if place_id < 0 {
        return Err(runtime_error(ServiceError::new(format!(
            "{member}: invalid placeId"
        ))));
    }
    let provider = teleport(host)?;
    if provider.disabled() || host.borrow().service_host.closing {
        return Err(runtime_error(ServiceError::new(
            "TeleportService: teleports are disabled in the local engine",
        )));
    }
    Err(runtime_error(ServiceError::new(format!(
        "{member}: the local engine has no place server to join"
    ))))
}

fn begin_teleport_async(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    if is_client(host) {
        return Err(mlua::Error::RuntimeError(
            "TeleportAsync called from Client".to_owned(),
        ));
    }
    let provider = teleport(host)?;
    if provider.disabled() || host.borrow().service_host.closing {
        return Err(runtime_error(ServiceError::new(
            "TeleportService: teleports are disabled in the local engine",
        )));
    }
    let place_id = arg_integer("TeleportAsync", 1, &at(&values, 0))?;
    if place_id < 0 {
        return Err(runtime_error(ServiceError::new(
            "TeleportAsync: invalid placeId",
        )));
    }
    let Value::Table(players) = at(&values, 1) else {
        return Err(runtime_error(ServiceError::new(
            "TeleportAsync: players must be a non-empty array of Player instances",
        )));
    };
    let mut ids = Vec::new();
    for item in players.clone().sequence_values::<Value>() {
        let item = item?;
        let Value::UserData(userdata) = item else {
            return Err(runtime_error(ServiceError::new(
                "TeleportAsync: players must be a non-empty array of Player instances",
            )));
        };
        let data = userdata.borrow::<InstanceData>()?;
        if data.instance.class_name() != "Player" {
            return Err(runtime_error(ServiceError::new(
                "TeleportAsync: players must be a non-empty array of Player instances",
            )));
        }
        let Some(user_id) = player_user_id(&data.instance) else {
            return Err(runtime_error(ServiceError::new(
                "TeleportAsync: players must be a non-empty array of Player instances",
            )));
        };
        ids.push(user_id);
    }
    if ids.is_empty() {
        return Err(runtime_error(ServiceError::new(
            "TeleportAsync: players must be a non-empty array of Player instances",
        )));
    }
    if ids.len() > 50 {
        return Err(runtime_error(ServiceError::new(
            "TeleportAsync: no more than 50 players can be teleported at once.",
        )));
    }
    let mut unique = std::collections::HashSet::new();
    if !ids.iter().all(|id| unique.insert(*id)) {
        return Err(runtime_error(ServiceError::new(
            "TeleportAsync: players must be a non-empty array of Player instances",
        )));
    }
    let options = teleport_options(host, &at(&values, 2))?;
    let now = now_ms(host)?;
    let outcome = provider
        .teleport_async(place_id, &ids, &options, now)
        .map_err(runtime_error)?;
    match outcome {
        TeleportAsyncOutcome::None => services::pack(lua, [Value::Nil]),
        TeleportAsyncOutcome::Reserved {
            access_code,
            private_server_id,
        } => {
            let dom = host.borrow().dom.clone();
            let instance = dom
                .create_for_load("TeleportAsyncResult")
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
            instance
                .load_property("ReservedServerAccessCode", Variant::String(access_code))
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
            instance
                .load_property("PrivateServerId", Variant::String(private_server_id))
                .map_err(|error| mlua::Error::RuntimeError(error.to_string()))?;
            let value = instance_api::instance_value(lua, host, &instance)?;
            services::pack(lua, [Value::UserData(value)])
        }
    }
}

fn teleport_options(host: &Rc<RefCell<HostState>>, value: &Value) -> mlua::Result<ServiceTable> {
    match value {
        Value::Nil => Ok(ServiceTable::new()),
        Value::Table(table) => table_to_service_table(host, table),
        Value::UserData(userdata) => {
            let data = userdata.borrow::<InstanceData>()?;
            if data.instance.class_name() != "TeleportOptions" {
                return Err(mlua::Error::RuntimeError(
                    "TeleportAsync: TeleportOptions not of correct type".to_owned(),
                ));
            }
            let mut table = ServiceTable::new();
            for name in [
                "ReservedServerId",
                "VipServerId",
                "ReservedServerAccessCode",
                "ServerInstanceId",
                "SpawnName",
            ] {
                if let Some(Variant::String(text)) = data.instance.get_property(name) {
                    table.insert_str(name, ServiceValue::str(&text));
                }
            }
            for name in ["ShouldReserveServer", "ForcePublicServer"] {
                if let Some(Variant::Bool(flag)) = data.instance.get_property(name) {
                    table.insert_str(name, ServiceValue::Bool(flag));
                }
            }
            if let Some(value) = host
                .borrow()
                .service_host
                .teleport_option_data
                .get(&data.instance.referent())
            {
                table.insert_str("TeleportData", value.clone());
            }
            Ok(table)
        }
        _ => Err(mlua::Error::RuntimeError(
            "TeleportAsync: TeleportOptions not of correct type".to_owned(),
        )),
    }
}

fn begin_reserve_server(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let place_id = arg_integer("ReserveServerAsync", 1, &at(&values, 0))?;
    let now = now_ms(host)?;
    let (access_code, private_server_id) = teleport(host)?
        .reserve_server_async(place_id, now)
        .map_err(runtime_error)?;
    services::pack(
        lua,
        [
            Value::String(lua.create_string(&access_code)?),
            Value::String(lua.create_string(&private_server_id)?),
        ],
    )
}

fn begin_get_player_place_instance(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let user_id = arg_integer("GetPlayerPlaceInstanceAsync", 1, &at(&values, 0))?;
    let now = now_ms(host)?;
    let Some((place_id, job_id)) = teleport(host)?
        .player_place_instance(user_id, now)
        .map_err(runtime_error)?
    else {
        return Err(runtime_error(ServiceError::new(
            "GetPlayerPlaceInstanceAsync: player is not in a local server",
        )));
    };
    services::pack(
        lua,
        [
            Value::Boolean(false),
            Value::String(lua.create_string("")?),
            Value::Number(place_id as f64),
            Value::String(lua.create_string(&job_id)?),
        ],
    )
}

fn begin_teleport_setting_get(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    if !is_client(host) {
        return Err(runtime_error(ServiceError::new(
            "TeleportService: teleport settings are client-only.",
        )));
    }
    let key = arg_utf8("GetTeleportSetting", 1, &at(&values, 0))?;
    let value = teleport(host)?.get_setting(&key);
    match value {
        Some(value) => services::pack(lua, [services::service_to_lua(lua, &value)?]),
        None => services::pack(lua, [Value::Nil]),
    }
}

fn begin_teleport_setting_set(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    if !is_client(host) {
        return Err(runtime_error(ServiceError::new(
            "TeleportService: teleport settings are client-only.",
        )));
    }
    let key = arg_utf8("SetTeleportSetting", 1, &at(&values, 0))?;
    let value = services::lua_to_service(host, &at(&values, 1))?;
    teleport(host)?.set_setting(&key, value);
    services::pack(lua, std::iter::empty())
}

fn begin_local_teleport_data(lua: &Lua, host: &Rc<RefCell<HostState>>) -> mlua::Result<Value> {
    if !is_client(host) {
        return services::pack(lua, [Value::Nil]);
    }
    match teleport(host)?.local_player_teleport_data() {
        Some(value) => services::pack(lua, [services::service_to_lua(lua, &value)?]),
        None => services::pack(lua, [Value::Nil]),
    }
}

fn begin_set_teleport_data(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    if data.instance.class_name() != "TeleportOptions" {
        return Err(mlua::Error::RuntimeError(
            "SetTeleportData is not a valid member of this instance".to_owned(),
        ));
    }
    let value = services::lua_to_service(host, &at(&values, 0))?;
    host.borrow_mut()
        .service_host
        .teleport_option_data
        .insert(data.instance.referent(), value);
    services::pack(lua, std::iter::empty())
}

fn begin_get_teleport_data(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    _values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let value = host
        .borrow()
        .service_host
        .teleport_option_data
        .get(&data.instance.referent())
        .cloned();
    match value {
        Some(value) => services::pack(lua, [services::service_to_lua(lua, &value)?]),
        None => services::pack(lua, [Value::Nil]),
    }
}

fn begin_get_product_info(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let id = arg_integer("GetProductInfoAsync", 1, &at(&values, 0))?;
    let info_type = match &at(&values, 1) {
        Value::Nil => "Asset".to_owned(),
        value => enum_item_name(value, "InfoType", "GetProductInfoAsync")?,
    };
    let table = marketplace(host)?
        .get_product_info(id, &info_type)
        .map_err(runtime_error)?;
    services::pack(
        lua,
        [services::service_to_lua(lua, &ServiceValue::Table(table))?],
    )
}

fn begin_user_owns_game_pass(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let user_id = arg_integer("UserOwnsGamePassAsync", 1, &at(&values, 0))?;
    let game_pass_id = arg_integer("UserOwnsGamePassAsync", 2, &at(&values, 1))?;
    let owned = marketplace(host)?.user_owns_game_pass(user_id, game_pass_id);
    services::pack(lua, [Value::Boolean(owned)])
}

/// Reads a player argument as a user id.
fn player_argument(host: &Rc<RefCell<HostState>>, value: &Value) -> mlua::Result<u64> {
    let _ = host;
    match value {
        Value::Integer(value) if *value >= 0 => Ok(*value as u64),
        Value::Number(value) if value.is_finite() && value.fract() == 0.0 && *value >= 0.0 => {
            Ok(*value as u64)
        }
        Value::UserData(userdata) => {
            let data = userdata.borrow::<InstanceData>()?;
            if data.instance.class_name() != "Player" {
                return Err(mlua::Error::RuntimeError(
                    "invalid Player argument".to_owned(),
                ));
            }
            player_user_id(&data.instance)
                .ok_or_else(|| mlua::Error::RuntimeError("invalid Player argument".to_owned()))
        }
        _ => Err(mlua::Error::RuntimeError(
            "invalid Player argument".to_owned(),
        )),
    }
}

/// The `MarketplaceService` receiver of a local prompt call.
fn prompt_service(
    this: &AnyUserData,
    member: &str,
) -> mlua::Result<(Instance, Rc<RefCell<HostState>>)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects a MarketplaceService")))?;
    if data.instance.class_name() != "MarketplaceService" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a MarketplaceService method"
        )));
    }
    Ok((data.instance.clone(), Rc::clone(&data.host)))
}

/// A required `Player` argument for a prompt method.
fn prompt_player(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    member: &str,
    position: usize,
) -> mlua::Result<Instance> {
    let Value::UserData(userdata) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Player expected, got {})",
            value.type_name()
        )));
    };
    let data = userdata.borrow::<InstanceData>().map_err(|_| {
        mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Player expected)"
        ))
    })?;
    let player = data.instance.clone();
    if !player.is_a("Player") {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #{position} to '{member}' (Player expected, got {})",
            player.class_name()
        )));
    }
    let _ = host;
    Ok(player)
}

/// Records a prompt that the local client will close without purchasing.
fn record_prompt(
    host: &Rc<RefCell<HostState>>,
    player: &Instance,
    member: &str,
    prompt: services::PendingPrompt,
) -> mlua::Result<()> {
    if host.borrow().kind == ScriptContextKind::Client {
        let local = host
            .borrow()
            .network
            .as_ref()
            .and_then(|network| network.borrow().local_player());
        if local != Some(player.referent()) {
            return Err(mlua::Error::RuntimeError(format!(
                "{member} can only prompt the local player from a LocalScript"
            )));
        }
    }
    let mut state = host.borrow_mut();
    // Only one prompt per player may be open; a second call before the first
    // resolves is ignored with no event and no error.
    if state
        .service_host
        .pending_prompts
        .iter()
        .any(|open| open.player() == player.referent())
    {
        return Ok(());
    }
    state.service_host.pending_prompts.push(prompt);
    Ok(())
}

/// The canonical unsupported-method error.
fn unsupported_marketplace(member: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "MarketplaceService: {member} is not available in the local engine."
    ))
}

/// A typed failure for a marketplace member backed by a web service.
fn remote_marketplace(member: &str, service: &str) -> mlua::Error {
    mlua::Error::RuntimeError(format!(
        "MarketplaceService:{member} requires the Roblox {service} service, which this client \
         does not have"
    ))
}

/// Validates the documented `PromptBulkPurchase` line-item shape.
fn bulk_line_items(value: &Value, member: &str) -> mlua::Result<Vec<services::BulkPromptItem>> {
    let Value::Table(items) = value else {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #2 to '{member}' (Array expected, got {})",
            value.type_name()
        )));
    };
    let mut converted = Vec::new();
    for item in items.clone().sequence_values::<Value>() {
        let item = item?;
        let Value::Table(item) = item else {
            return Err(mlua::Error::RuntimeError(format!(
                "invalid argument #2 to '{member}' (line item table expected)"
            )));
        };
        let kind = item.get::<Value>("Type")?;
        let product_type = enum_item_name(&kind, "MarketplaceProductType", member)?;
        let id = match item.get::<Value>("Id")? {
            Value::String(text) => text.to_str()?.to_string(),
            Value::Integer(number) if number > 0 => number.to_string(),
            Value::Number(number)
                if number.is_finite() && number.fract() == 0.0 && number > 0.0 =>
            {
                (number as i64).to_string()
            }
            _ => {
                return Err(mlua::Error::RuntimeError(format!(
                    "invalid argument #2 to '{member}' (line item Id must be a string)"
                )));
            }
        };
        if let Value::Table(options) = item.get::<Value>("PurchaseOptions")? {
            let options = options
                .sequence_values::<Value>()
                .collect::<mlua::Result<Vec<_>>>()?;
            if options.len() > 1 {
                return Err(mlua::Error::RuntimeError(format!(
                    "invalid argument #2 to '{member}' (PurchaseOptions supports one entry)"
                )));
            }
            for option in options {
                let Value::Table(option) = option else {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #2 to '{member}' (PurchaseOptions entry must be a table)"
                    )));
                };
                let kind = enum_item_name(&option.get::<Value>("Type")?, "PurchaseOption", member)?;
                if kind == "TimedOption" {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #2 to '{member}' (TimedOption is no longer accepted)"
                    )));
                }
            }
        }
        converted.push(services::BulkPromptItem { product_type, id });
    }
    if converted.len() > 20 {
        return Err(mlua::Error::RuntimeError(format!(
            "invalid argument #2 to '{member}' (no more than 20 line items can be added)"
        )));
    }
    Ok(converted)
}

fn begin_player_owns(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
    asset: bool,
) -> mlua::Result<Value> {
    let user_id = player_argument(host, &at(&values, 0))?;
    let id = arg_integer("PlayerOwnsAssetAsync", 2, &at(&values, 1))?;
    let provider = marketplace(host)?;
    let owned = if asset {
        provider.player_owns_asset(user_id as i64, id)
    } else {
        provider.player_owns_bundle(user_id as i64, id)
    };
    services::pack(lua, [Value::Boolean(owned)])
}

fn begin_developer_products(lua: &Lua, host: &Rc<RefCell<HostState>>) -> mlua::Result<Value> {
    let pages = marketplace(host)?.developer_products();
    page_pack(lua, host, "Pages", &pages)
}

fn begin_prompt(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
    kind: PromptEventKind,
) -> mlua::Result<Value> {
    let user_id = player_argument(host, &at(&values, 0))?;
    let item = arg_integer("Prompt", 2, &at(&values, 1))?;
    marketplace(host)?
        .prompt(kind, user_id, item.max(0) as u64)
        .map_err(runtime_error)?;
    let _ = lua;
    services::pack(lua, std::iter::empty())
}

fn begin_set_metadata(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let class = data.instance.class_name();
    if class != "DataStoreSetOptions" && class != "DataStoreIncrementOptions" {
        return Err(mlua::Error::RuntimeError(
            "SetMetadata is not a valid member of this instance".to_owned(),
        ));
    }
    let Value::Table(table) = at(&values, 0) else {
        return Err(mlua::Error::RuntimeError(
            "513: Attribute metadata format is invalid.".to_owned(),
        ));
    };
    let converted = table_to_service_table(host, &table)?;
    datastore(host)?
        .validate_metadata(&converted)
        .map_err(runtime_error)?;
    host.borrow_mut()
        .service_host
        .option_metadata
        .insert(data.instance.referent(), converted);
    services::pack(lua, std::iter::empty())
}

fn begin_get_metadata(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    _values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let referent = data.instance.referent();
    let table = if data.instance.class_name() == "DataStoreKeyInfo" {
        host.borrow()
            .service_host
            .key_infos
            .get(&referent)
            .map(|info| info.metadata.clone())
            .unwrap_or_default()
    } else {
        host.borrow()
            .service_host
            .option_metadata
            .get(&referent)
            .cloned()
            .unwrap_or_default()
    };
    services::pack(
        lua,
        [services::service_to_lua(lua, &ServiceValue::Table(table))?],
    )
}

fn begin_get_user_ids(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    this: &AnyUserData,
    _values: Vec<Value>,
) -> mlua::Result<Value> {
    let data = this.borrow::<InstanceData>()?;
    let ids = host
        .borrow()
        .service_host
        .key_infos
        .get(&data.instance.referent())
        .map(|info| info.user_ids.clone())
        .unwrap_or_default();
    let table = lua.create_table()?;
    for (index, id) in ids.iter().enumerate() {
        table.set(index + 1, *id as f64)?;
    }
    services::pack(lua, [Value::Table(table)])
}

fn begin_bind_receipt_handler(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: Vec<Value>,
) -> mlua::Result<Value> {
    let transaction = enum_item_name(&at(&values, 0), "ReceiptType", "BindReceiptHandler")?;
    if transaction != "DeveloperProduct" {
        return Err(runtime_error(ServiceError::new(
            "BindReceiptHandler: receipt type is not available in the local engine",
        )));
    }
    let callback = match at(&values, 1) {
        Value::Function(callback) => callback,
        other => return Err(type_error("BindReceiptHandler", 2, "function", &other)),
    };
    let products = match at(&values, 2) {
        Value::Nil => None,
        Value::Table(table) => {
            let mut products = Vec::new();
            for item in table.clone().sequence_values::<Value>() {
                let item = item?;
                let number = match item {
                    Value::Integer(number) => number,
                    Value::Number(number) if number.is_finite() && number.fract() == 0.0 => {
                        number as i64
                    }
                    _ => {
                        return Err(runtime_error(ServiceError::new(
                            "BindReceiptHandler: invalid filter",
                        )));
                    }
                };
                products.push(number.max(0) as u64);
            }
            Some(products)
        }
        _ => {
            return Err(runtime_error(ServiceError::new(
                "BindReceiptHandler: invalid filter",
            )));
        }
    };
    {
        let state = host.borrow();
        for handler in &state.service_host.receipt_handlers {
            match (&handler.products, &products) {
                (None, None) => {
                    return Err(runtime_error(ServiceError::new(
                        "BindReceiptHandler: handler already registered",
                    )));
                }
                (Some(existing), Some(requested))
                    if requested.iter().any(|product| existing.contains(product)) =>
                {
                    return Err(runtime_error(ServiceError::new(
                        "BindReceiptHandler: handler already registered",
                    )));
                }
                _ => {}
            }
        }
    }
    let (script, core) = {
        let state = host.borrow();
        (state.current_script(), state.is_core_script_current())
    };
    let connection = {
        let mut state = host.borrow_mut();
        let connection = state.next_connection;
        state.next_connection += 1;
        let signal = HostSignal::Object {
            domain: SUBSCRIPTION_DOMAIN + 1,
            id: connection,
            name: "ReceiptHandler".to_owned(),
        };
        state
            .connections
            .entry(signal.clone())
            .or_default()
            .push(connection);
        state.connection_records.insert(
            connection,
            ConnectionRecord {
                signal,
                handler: ConnectionHandler::Function(callback.clone()),
                once: false,
                live: true,
                script,
                core,
            },
        );
        state
            .service_host
            .receipt_handlers
            .push(services::ReceiptHandler {
                connection,
                products,
                callback,
            });
        connection
    };
    let userdata = lua.create_userdata(signal_api::ConnectionData {
        id: connection,
        host: Rc::clone(host),
    })?;
    services::pack(lua, [Value::UserData(userdata)])
}
