//! The host-neutral network boundary: remote events, remote functions and the
//! `Players` service.
//!
//! `rbx-script` owns the script-facing half of replication but no network
//! transport. The integration layer installs a [`NetworkService`] with
//! [`crate::ScriptContext::set_network_service`]; the host translates between
//! Luau values and [`RemoteValue`] graphs, and the service translates those
//! graphs to and from its wire model.
//!
//! The remote value model mirrors the script rules of
//! `docs/spec/net-replication.md` section 3.10: numbers, strings, buffers,
//! tables, instances, enum items and datatypes cross; functions, threads,
//! unsupported userdata, native vectors and cyclic tables do not.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use mlua::{AnyUserData, Function, Lua, MultiValue, Value};
use rbx_variant::{Ref, Variant};

use crate::error::{IntoLuaResult, ScriptError};
use crate::host::{
    HostState, ScriptContextKind, create_function_thread, next_depth, resume_thread,
};
use crate::instance_api::{self, InstanceData};
use crate::signal_api::{self, HostSignal};
use crate::{convert, enum_api};

/// The maximum table nesting depth one message may use.
pub const MAX_REMOTE_TABLE_DEPTH: u32 = 128;

/// The identity of one table in a [`RemoteGraph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RemoteTableId(u32);

impl RemoteTableId {
    /// Wraps a raw table index.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw table index.
    pub const fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for RemoteTableId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// One value that crosses a remote boundary.
///
/// The variant set is deliberately narrower than [`Variant`]: values that the
/// replication rules turn into `nil` (functions, threads, unsupported
/// userdata and native vectors) are never represented.
#[derive(Debug, Clone, PartialEq)]
pub enum RemoteValue {
    /// Lua `nil`, including a tuple position that must stay significant.
    Nil,
    /// A boolean.
    Bool(bool),
    /// A Luau number, stored as a double.
    Number(f64),
    /// A byte string.
    String(Vec<u8>),
    /// A Luau buffer.
    Buffer(Vec<u8>),
    /// A table reference into the enclosing [`RemoteGraph`].
    Table(RemoteTableId),
    /// An instance reference by tree handle.
    Instance(Ref),
    /// An enum item, identified by enumeration name and numeric value.
    Enum {
        /// The enumeration name, for example `"Material"`.
        enumeration: String,
        /// The item's numeric value.
        value: u32,
    },
    /// A Roblox datatype value such as `Vector3` or `CFrame`.
    Datatype(Variant),
}

impl RemoteValue {
    /// The value's kind, for diagnostics and table-key conversion.
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::Nil => "nil",
            Self::Bool(_) => "boolean",
            Self::Number(_) => "number",
            Self::String(_) => "string",
            Self::Buffer(_) => "buffer",
            Self::Table(_) => "table",
            Self::Instance(_) => "Instance",
            Self::Enum { .. } => "EnumItem",
            Self::Datatype(_) => "datatype",
        }
    }
}

/// One table of a [`RemoteGraph`], with its entries in insertion order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteTable {
    entries: Vec<(RemoteValue, RemoteValue)>,
}

impl RemoteTable {
    /// The entries in insertion order.
    pub fn entries(&self) -> &[(RemoteValue, RemoteValue)] {
        &self.entries
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the table has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks a key up.
    pub fn get(&self, key: &RemoteValue) -> Option<&RemoteValue> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, value)| value)
    }
}

/// The arena of tables one remote message's values may reference.
///
/// A graph is built explicitly so a sender can share a sub-table or detect a
/// cycle before the message leaves. The host rejects cyclic Lua tables at the
/// boundary, so a graph built from scripts is always acyclic.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteGraph {
    tables: Vec<RemoteTable>,
}

impl RemoteGraph {
    /// Creates an empty graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// The tables in the graph, in creation order.
    pub fn tables(&self) -> &[RemoteTable] {
        &self.tables
    }

    /// One table, if the id is in range.
    pub fn get_table(&self, id: RemoteTableId) -> Option<&RemoteTable> {
        self.tables.get(id.0 as usize)
    }

    /// The table count.
    pub fn len(&self) -> usize {
        self.tables.len()
    }

    /// Whether the graph has no tables.
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// Adds an empty table and returns its id.
    pub fn new_table(&mut self) -> RemoteTableId {
        let id = RemoteTableId::new(self.tables.len() as u32);
        self.tables.push(RemoteTable::default());
        id
    }

    /// Inserts an entry, replacing an existing key.
    ///
    /// A `nil` key is rejected, and a `nil` value removes the entry, matching
    /// the Lua table semantics the replication rules describe.
    pub fn insert(
        &mut self,
        table: RemoteTableId,
        key: RemoteValue,
        value: RemoteValue,
    ) -> Result<(), NetworkError> {
        if matches!(key, RemoteValue::Nil) {
            return Err(NetworkError::NilTableKey);
        }
        let slot = self
            .tables
            .get_mut(table.0 as usize)
            .ok_or(NetworkError::UnknownTable(table))?;
        let existing = slot
            .entries
            .iter()
            .position(|(existing, _)| *existing == key);
        match (existing, value) {
            (Some(index), RemoteValue::Nil) => {
                slot.entries.remove(index);
            }
            (Some(index), value) => slot.entries[index].1 = value,
            (None, RemoteValue::Nil) => {}
            (None, value) => slot.entries.push((key, value)),
        }
        Ok(())
    }
}

/// One decoded argument tuple together with its table arena.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteArgs {
    /// The table arena for [`Self::values`].
    pub graph: RemoteGraph,
    /// The tuple positions, in order.
    pub values: Vec<RemoteValue>,
}

impl RemoteArgs {
    /// Builds a tuple with an empty table arena.
    pub fn plain(values: Vec<RemoteValue>) -> Self {
        Self {
            graph: RemoteGraph::new(),
            values,
        }
    }

    /// Splits the tuple into its graph and values.
    pub fn into_parts(self) -> (RemoteGraph, Vec<RemoteValue>) {
        (self.graph, self.values)
    }
}

/// An invocation token chosen by the network service.
///
/// The service associates the token with its own wire call identity, and the
/// host associates it with the suspended caller thread or the callback it must
/// answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RemoteCall(u64);

impl RemoteCall {
    /// Wraps a raw token.
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw token.
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for RemoteCall {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// Why a value or an operation could not reach the network service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkError {
    /// No network service is installed in this script context.
    NoService,
    /// A table referenced an id outside its graph.
    UnknownTable(RemoteTableId),
    /// A Lua table contains a cycle.
    CyclicTable,
    /// A table nested deeper than [`MAX_REMOTE_TABLE_DEPTH`].
    TableNestingTooDeep,
    /// A table key was `nil`.
    NilTableKey,
    /// The service rejected the operation.
    Rejected(String),
}

impl fmt::Display for NetworkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoService => formatter.write_str("no network service is installed"),
            Self::UnknownTable(id) => write!(formatter, "unknown remote table {id}"),
            Self::CyclicTable => formatter.write_str("tables cannot be cyclic"),
            Self::TableNestingTooDeep => {
                write!(
                    formatter,
                    "table nesting exceeds {MAX_REMOTE_TABLE_DEPTH} levels"
                )
            }
            Self::NilTableKey => formatter.write_str("a table key cannot be nil"),
            Self::Rejected(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for NetworkError {}

/// One text-chat message that crosses the network.
///
/// The host carries the message as a flat record: the channel is an instance
/// in each side's tree, the sender is identified by the `TextSource` user id
/// and name, and the engine assigns the message id and timestamp. Offline
/// sessions do not filter, so `status` is `TextChatMessageStatus.Success`.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessageData {
    /// The `TextChannel` the message was sent to.
    pub channel: Ref,
    /// The channel's name, used to resolve the peer-side instance.
    pub channel_name: String,
    /// The message text.
    pub text: String,
    /// Caller metadata.
    pub metadata: String,
    /// Engine-assigned message id, used by the UI to update one message.
    pub message_id: String,
    /// Milliseconds since the Unix epoch.
    pub timestamp_ms: i64,
    /// The sender's `Player.UserId`.
    pub sender_user_id: i64,
    /// The sender's `TextSource` name.
    pub sender_name: String,
    /// The sender's display name.
    pub sender_display_name: String,
    /// Decorated prefix text added by an `OnIncomingMessage` callback.
    pub prefix_text: String,
    /// The numeric `TextChatMessageStatus`.
    pub status: u32,
}

/// An occurrence the network service delivers to the script host.
#[derive(Debug, Clone, PartialEq)]
pub enum NetworkEvent {
    /// A `Player` joined. Fires `Players.PlayerAdded`.
    PlayerAdded(Ref),
    /// A `Player` is leaving. Fires `Players.PlayerRemoving` before removal.
    PlayerRemoving {
        /// The leaving player.
        player: Ref,
        /// The `PlayerExitReason` value; `Unknown` is zero.
        reason: u32,
    },
    /// A reliable or unreliable remote event arrived.
    RemoteEvent {
        /// The remote instance in this context's tree.
        remote: Ref,
        /// The sending player, on the server.
        sender: Option<Ref>,
        /// The argument tuple.
        args: RemoteArgs,
    },
    /// A remote function was invoked on this context.
    RemoteInvocation {
        /// The token the host must answer with.
        call: RemoteCall,
        /// The remote instance in this context's tree.
        remote: Ref,
        /// The invoking player, on the server.
        sender: Option<Ref>,
        /// The argument tuple.
        args: RemoteArgs,
    },
    /// A remote function this context invoked completed.
    RemoteResult {
        /// The token returned by the invoking trait method.
        call: RemoteCall,
        /// The callback's return tuple, or its error text.
        result: Result<RemoteArgs, String>,
    },
    /// A client sent a text-chat message to the server.
    ChatSend {
        /// The `TextChannel` in the server tree.
        channel: Ref,
        /// The sending player.
        sender: Ref,
        /// The message record.
        message: ChatMessageData,
    },
    /// The server delivered a text-chat message to this client.
    ChatReceived {
        /// The message record.
        message: ChatMessageData,
    },
}

/// The networking service the script host talks to.
///
/// The context calls [`NetworkService::receive`] at the start of every frame,
/// dispatches the events from [`NetworkService::take_events`], and calls
/// [`NetworkService::send`] after the `Heartbeat` drain. Remote methods called
/// by scripts reach the service directly.
///
/// Every method takes `&mut self` because the service owns its transport
/// state; the host never calls into the service while a Lua thread is running
/// other than from a script-facing member call.
pub trait NetworkService {
    /// The client's local player, as a handle in the client tree.
    ///
    /// Returns `None` on the server.
    fn local_player(&self) -> Option<Ref>;

    /// Runs the frame's receive phase.
    fn receive(&mut self) -> Result<(), NetworkError>;

    /// Takes the events received since the previous call, in arrival order.
    fn take_events(&mut self) -> Vec<NetworkEvent>;

    /// Runs the frame's send phase.
    fn send(&mut self) -> Result<(), NetworkError>;

    /// Fires a remote event at the server from a client.
    fn fire_server(
        &mut self,
        remote: Ref,
        args: RemoteArgs,
        reliable: bool,
    ) -> Result<(), NetworkError>;

    /// Fires a remote event at one client from the server.
    fn fire_client(
        &mut self,
        player: Ref,
        remote: Ref,
        args: RemoteArgs,
        reliable: bool,
    ) -> Result<(), NetworkError>;

    /// Fires a remote event at every connected client from the server.
    fn fire_all_clients(
        &mut self,
        remote: Ref,
        args: RemoteArgs,
        reliable: bool,
    ) -> Result<(), NetworkError>;

    /// Invokes a remote function on the server from a client.
    fn invoke_server(&mut self, remote: Ref, args: RemoteArgs) -> Result<RemoteCall, NetworkError>;

    /// Invokes a remote function on one client from the server.
    fn invoke_client(
        &mut self,
        player: Ref,
        remote: Ref,
        args: RemoteArgs,
    ) -> Result<RemoteCall, NetworkError>;

    /// Answers an invocation delivered as [`NetworkEvent::RemoteInvocation`].
    fn respond(
        &mut self,
        call: RemoteCall,
        result: Result<RemoteArgs, String>,
    ) -> Result<(), NetworkError>;

    /// Registers or unregisters a handler for a remote event.
    fn set_event_handler(&mut self, remote: Ref, connected: bool) -> Result<(), NetworkError>;

    /// Marks whether a remote function has a callback on this side.
    fn set_function_ready(&mut self, remote: Ref, ready: bool) -> Result<(), NetworkError>;

    /// Sends one text-chat message from the client to the server.
    ///
    /// The default does nothing, which keeps a context without text-chat
    /// transport local-only.
    fn send_chat(&mut self, _message: ChatMessageData) -> Result<(), NetworkError> {
        Ok(())
    }

    /// Delivers one text-chat message from the server to one client, or to
    /// every client when `recipient` is `None`.
    ///
    /// The default does nothing; a local server with no clients has no
    /// recipient.
    fn deliver_chat(
        &mut self,
        _recipient: Option<Ref>,
        _message: ChatMessageData,
    ) -> Result<(), NetworkError> {
        Ok(())
    }

    /// Whether the service consumes the tree's occurrence queue itself.
    ///
    /// A replication server observes property and structure changes through
    /// [`rbx_dom::Dom::drain_events`] at its send point. When this returns
    /// `true`, the script host leaves occurrences in the queue after its
    /// observer has dispatched them, so the service can drain them.
    fn consumes_dom_events(&self) -> bool {
        false
    }

    /// The transport's round-trip latency in milliseconds.
    ///
    /// `Player:GetNetworkPing` reports this in seconds. The default is zero:
    /// the in-process local transports measure no latency of their own.
    fn latency_ms(&self) -> f64 {
        0.0
    }

    /// Kicks one player off the server.
    ///
    /// Returns whether the transport disconnected `player`. `false` leaves
    /// the caller to remove the player from the tree itself.
    fn kick_player(&mut self, _player: Ref, _message: Option<&str>) -> bool {
        false
    }
}

/// The callback thread this invocation belongs to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RemoteResponse {
    pub(crate) call: RemoteCall,
}

/// The network service installed in a context, if any.
fn service(host: &Rc<RefCell<HostState>>) -> Option<Rc<RefCell<dyn NetworkService>>> {
    host.borrow().network.clone()
}

// -- Lua to remote ---------------------------------------------------------

struct Builder {
    graph: RemoteGraph,
    seen: HashMap<usize, RemoteTableId>,
    visiting: HashSet<usize>,
}

impl Builder {
    fn new() -> Self {
        Self {
            graph: RemoteGraph::new(),
            seen: HashMap::new(),
            visiting: HashSet::new(),
        }
    }
}

fn value_to_remote(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    builder: &mut Builder,
    value: &Value,
    depth: u32,
) -> Result<RemoteValue, ScriptError> {
    if depth > MAX_REMOTE_TABLE_DEPTH {
        return Err(ScriptError::Network(NetworkError::TableNestingTooDeep));
    }
    Ok(match value {
        Value::Nil => RemoteValue::Nil,
        Value::Boolean(value) => RemoteValue::Bool(*value),
        Value::Integer(value) => RemoteValue::Number(*value as f64),
        Value::Number(value) => RemoteValue::Number(*value),
        Value::String(text) => RemoteValue::String(text.as_bytes().to_vec()),
        Value::Buffer(buffer) => RemoteValue::Buffer(buffer.to_vec()),
        Value::Table(table) => table_to_remote(lua, host, builder, table, depth)?,
        Value::UserData(userdata) => userdata_to_remote(lua, host, userdata)?,
        // Functions, threads, native vectors, error objects and unknown
        // values become `nil`, per the argument serialisation rules.
        _ => RemoteValue::Nil,
    })
}

fn userdata_to_remote(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    userdata: &AnyUserData,
) -> Result<RemoteValue, ScriptError> {
    if userdata.is::<InstanceData>() {
        let data = userdata.borrow::<InstanceData>()?;
        return Ok(RemoteValue::Instance(data.instance.referent()));
    }
    if userdata.is::<enum_api::EnumItemData>() {
        let data = userdata.borrow::<enum_api::EnumItemData>()?;
        return Ok(RemoteValue::Enum {
            enumeration: data.enum_name.clone(),
            value: data.value,
        });
    }
    match convert::lua_to_variant(lua, host, &Value::UserData(userdata.clone()), None) {
        Ok(Variant::Ref(Some(referent))) => Ok(RemoteValue::Instance(referent)),
        Ok(Variant::Ref(None)) => Ok(RemoteValue::Nil),
        Ok(variant) => Ok(RemoteValue::Datatype(variant)),
        // Unsupported userdata (`RBXScriptSignal`, `newproxy()` values and the
        // like) crosses as `nil`.
        Err(_) => Ok(RemoteValue::Nil),
    }
}

/// Converts one table key.
///
/// Keys that have no remote representation still have to stay keys: the
/// canonical rule stringifies them, so a function, thread, native vector or
/// unsupported userdata key becomes the same text `rbx_net` would produce for
/// that kind.
fn key_to_remote(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    builder: &mut Builder,
    value: &Value,
    depth: u32,
) -> Result<RemoteValue, ScriptError> {
    match value {
        Value::Nil => Err(ScriptError::Network(NetworkError::NilTableKey)),
        Value::Function(_) => Ok(RemoteValue::String(b"function".to_vec())),
        Value::Thread(_) => Ok(RemoteValue::String(b"thread".to_vec())),
        Value::Vector(_) => Ok(RemoteValue::String(b"vector".to_vec())),
        Value::LightUserData(_) | Value::Error(_) | Value::Other(_) => {
            Ok(RemoteValue::String(b"userdata".to_vec()))
        }
        Value::UserData(userdata) => {
            if userdata.is::<InstanceData>() || userdata.is::<enum_api::EnumItemData>() {
                return value_to_remote(lua, host, builder, value, depth);
            }
            match convert::lua_to_variant(lua, host, value, None) {
                Ok(Variant::Ref(Some(referent))) => Ok(RemoteValue::Instance(referent)),
                Ok(Variant::Ref(None)) | Ok(Variant::Enum(_)) | Err(_) => {
                    Ok(RemoteValue::String(b"userdata".to_vec()))
                }
                Ok(variant) => Ok(RemoteValue::Datatype(variant)),
            }
        }
        _ => value_to_remote(lua, host, builder, value, depth),
    }
}

fn table_to_remote(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    builder: &mut Builder,
    table: &mlua::Table,
    depth: u32,
) -> Result<RemoteValue, ScriptError> {
    let pointer = table.to_pointer() as usize;
    if let Some(id) = builder.seen.get(&pointer) {
        return Ok(RemoteValue::Table(*id));
    }
    if builder.visiting.contains(&pointer) {
        return Err(ScriptError::Network(NetworkError::CyclicTable));
    }
    let id = builder.graph.new_table();
    builder.seen.insert(pointer, id);
    builder.visiting.insert(pointer);
    let mut result = Ok(());
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, value) = match pair {
            Ok(pair) => pair,
            Err(error) => {
                result = Err(ScriptError::from(error));
                break;
            }
        };
        let key = key_to_remote(lua, host, builder, &key, depth + 1);
        let value = value_to_remote(lua, host, builder, &value, depth + 1);
        match (key, value) {
            (Ok(key), Ok(value)) => {
                if let Err(error) = builder.graph.insert(id, key, value) {
                    result = Err(ScriptError::Network(error));
                    break;
                }
            }
            (Err(error), _) | (_, Err(error)) => {
                result = Err(error);
                break;
            }
        }
    }
    builder.visiting.remove(&pointer);
    result?;
    Ok(RemoteValue::Table(id))
}

/// Converts a Lua argument tuple to the host-neutral remote form.
pub(crate) fn values_to_remote(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    values: impl IntoIterator<Item = Value>,
) -> Result<RemoteArgs, ScriptError> {
    let mut builder = Builder::new();
    let mut tuple = Vec::new();
    for value in values {
        tuple.push(value_to_remote(lua, host, &mut builder, &value, 0)?);
    }
    Ok(RemoteArgs {
        graph: builder.graph,
        values: tuple,
    })
}

// -- Remote to Lua ---------------------------------------------------------

/// Converts a remote argument tuple to Lua values.
pub(crate) fn remote_args_to_values(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    args: &RemoteArgs,
) -> Result<Vec<Value>, ScriptError> {
    let mut tables = Vec::with_capacity(args.graph.tables().len());
    for _ in args.graph.tables() {
        tables.push(lua.create_table()?);
    }
    for (index, table) in args.graph.tables().iter().enumerate() {
        let target = tables[index].clone();
        for (key, value) in table.entries() {
            let key = remote_value_to_lua(lua, host, key, &tables)?;
            let value = remote_value_to_lua(lua, host, value, &tables)?;
            if !matches!(key, Value::Nil) {
                target.raw_set(key, value)?;
            }
        }
    }
    let mut values = Vec::with_capacity(args.values.len());
    for value in &args.values {
        values.push(remote_value_to_lua(lua, host, value, &tables)?);
    }
    Ok(values)
}

fn remote_value_to_lua(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    value: &RemoteValue,
    tables: &[mlua::Table],
) -> Result<Value, ScriptError> {
    Ok(match value {
        RemoteValue::Nil => Value::Nil,
        RemoteValue::Bool(value) => Value::Boolean(*value),
        RemoteValue::Number(value) => Value::Number(*value),
        RemoteValue::String(bytes) => Value::String(lua.create_string(bytes)?),
        RemoteValue::Buffer(bytes) => Value::Buffer(lua.create_buffer(bytes)?),
        RemoteValue::Table(id) => match tables.get(id.get() as usize) {
            Some(table) => Value::Table(table.clone()),
            None => Value::Nil,
        },
        RemoteValue::Instance(referent) => match host.borrow().instance(*referent) {
            Some(instance) => Value::UserData(instance_api::instance_value(lua, host, &instance)?),
            None => Value::Nil,
        },
        RemoteValue::Enum { enumeration, value } => {
            enum_item_value(lua, host, enumeration, *value)?
        }
        RemoteValue::Datatype(variant) => convert::variant_to_lua(lua, host, variant)?,
    })
}

fn enum_item_value(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    enumeration: &str,
    value: u32,
) -> Result<Value, ScriptError> {
    let items = host
        .borrow()
        .metadata
        .enum_items(enumeration)
        .unwrap_or_default();
    let Some((name, _)) = items.iter().find(|(_, item)| *item == value) else {
        // An enum item unknown to the local metadata has no userdata form;
        // its numeric value is the least surprising representation.
        return Ok(Value::Integer(i64::from(value)));
    };
    let item = enum_api::item_value(lua, host, enumeration, name)?;
    Ok(Value::UserData(item))
}

// -- Member and callback hooks --------------------------------------------

/// The remote member function for an instance, if `key` names one.
pub(crate) fn member_function(
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Option<Function> {
    let class = instance.class_name();
    let allowed = match class {
        "RemoteEvent" | "UnreliableRemoteEvent" => {
            matches!(key, "FireServer" | "FireClient" | "FireAllClients")
        }
        "RemoteFunction" => matches!(key, "InvokeServer" | "InvokeClient"),
        "Players" => matches!(
            key,
            "GetPlayers"
                | "GetPlayerFromCharacter"
                | "GetPlayerByUserId"
                | "CreateHumanoidModelFromUserIdAsync"
                | "CreateHumanoidModelFromDescriptionAsync"
        ),
        _ => false,
    };
    if !allowed {
        return None;
    }
    host.borrow().functions.net_methods.get(key).cloned()
}

/// A host-owned special property: `Players.LocalPlayer` and the
/// `RemoteFunction` callback properties.
pub(crate) fn special_property(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    key: &str,
) -> Result<Option<Value>, ScriptError> {
    let class = instance.class_name();
    if class == "Players" && key == "LocalPlayer" {
        if host.borrow().kind != ScriptContextKind::Client {
            return Ok(Some(Value::Nil));
        }
        let Some(local) = service(host).and_then(|service| service.borrow().local_player()) else {
            return Ok(Some(Value::Nil));
        };
        let Some(local) = host.borrow().instance(local) else {
            return Ok(Some(Value::Nil));
        };
        return Ok(Some(Value::UserData(instance_api::instance_value(
            lua, host, &local,
        )?)));
    }
    if class == "RemoteFunction" && matches!(key, "OnServerInvoke" | "OnClientInvoke") {
        let referent = instance.referent();
        let callback = {
            let state = host.borrow();
            if key == "OnServerInvoke" {
                state.on_server_invoke.get(&referent).cloned()
            } else {
                state.on_client_invoke.get(&referent).cloned()
            }
        };
        // An unassigned callback falls through to the generic member path,
        // which keeps the declared callback present as a function.
        return Ok(callback.map(Value::Function));
    }
    Ok(None)
}

/// Writes a host-owned special member. Returns whether the name was handled.
pub(crate) fn write_member(
    _lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    instance: &rbx_dom::Instance,
    name: &str,
    value: &Value,
) -> Result<bool, ScriptError> {
    let class = instance.class_name();
    if class == "Players" && name == "LocalPlayer" {
        return Err(ScriptError::ReadOnlyProperty(name.to_owned()));
    }
    if class != "RemoteFunction" || !matches!(name, "OnServerInvoke" | "OnClientInvoke") {
        return Ok(false);
    }
    let callback = match value {
        Value::Nil => None,
        Value::Function(callback) => Some(callback.clone()),
        _ => {
            return Err(ScriptError::InvalidPropertyType {
                property: name.to_owned(),
                expected: "a function or nil",
            });
        }
    };
    let referent = instance.referent();
    let ready = callback.is_some();
    {
        let mut state = host.borrow_mut();
        let map = if name == "OnServerInvoke" {
            &mut state.on_server_invoke
        } else {
            &mut state.on_client_invoke
        };
        match callback {
            Some(callback) => {
                map.insert(referent, callback);
            }
            None => {
                map.remove(&referent);
            }
        }
    }
    let own_side = (name == "OnServerInvoke" && host.borrow().kind == ScriptContextKind::Server)
        || (name == "OnClientInvoke" && host.borrow().kind == ScriptContextKind::Client);
    if own_side && let Some(service) = service(host) {
        // A callback assigned before the remote has a network identity still
        // runs for local calls; registration is best effort.
        let _ = service.borrow_mut().set_function_ready(referent, ready);
    }
    Ok(true)
}

/// Drops host-owned callback state for a destroyed instance.
pub(crate) fn instance_destroyed(host: &Rc<RefCell<HostState>>, referent: Ref) {
    let mut state = host.borrow_mut();
    state.on_server_invoke.remove(&referent);
    state.on_client_invoke.remove(&referent);
}

/// Re-evaluates whether a remote-event signal has a live handler.
///
/// The host calls this after any connection change so the network layer can
/// keep the missing-handler queue in step with scripts.
pub(crate) fn refresh_event_handler(
    host: &Rc<RefCell<HostState>>,
    signal: &HostSignal,
) -> Result<(), ScriptError> {
    let HostSignal::Named { instance, name } = signal else {
        return Ok(());
    };
    let connected = {
        let state = host.borrow();
        let Some(remote) = state.instance(*instance) else {
            return Ok(());
        };
        let class = remote.class_name();
        if !matches!(class, "RemoteEvent" | "UnreliableRemoteEvent") {
            return Ok(());
        }
        let side = match name.as_str() {
            "OnServerEvent" => ScriptContextKind::Server,
            "OnClientEvent" => ScriptContextKind::Client,
            _ => return Ok(()),
        };
        if side != state.kind {
            return Ok(());
        }
        state.connections.get(signal).is_some_and(|ids| {
            ids.iter().any(|id| {
                state
                    .connection_records
                    .get(id)
                    .is_some_and(|record| record.live)
            })
        })
    };
    if let Some(service) = service(host) {
        let _ = service.borrow_mut().set_event_handler(*instance, connected);
    }
    Ok(())
}

// -- Frame receive and send ------------------------------------------------

/// Runs the receive phase and dispatches its events.
pub(crate) fn receive_phase(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    if let Some(service) = service(host)
        && let Err(error) = service.borrow_mut().receive()
    {
        host.borrow_mut().network_errors.push(error);
    }
    dispatch_pending_events(lua, host)
}

/// Runs the send phase.
pub(crate) fn send_phase(host: &Rc<RefCell<HostState>>) {
    if let Some(service) = service(host)
        && let Err(error) = service.borrow_mut().send()
    {
        host.borrow_mut().network_errors.push(error);
    }
}

fn dispatch_pending_events(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<(), ScriptError> {
    let Some(service) = service(host) else {
        return Ok(());
    };
    let events = service.borrow_mut().take_events();
    for event in events {
        dispatch_event(lua, host, event)?;
    }
    Ok(())
}

fn dispatch_event(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    event: NetworkEvent,
) -> Result<(), ScriptError> {
    match event {
        NetworkEvent::PlayerAdded(player) => {
            fire_players_signal(lua, host, "PlayerAdded", player, None)?;
            // The lookup must not borrow while the hook runs: an `if let`
            // over a `Ref` keeps the borrow for the whole body, and creating
            // or destroying the chat objects inside it re-enters the host.
            let instance = host.borrow().instance(player);
            if let Some(instance) = instance {
                crate::textchat::on_player_added(host, &instance);
            }
            Ok(())
        }
        NetworkEvent::PlayerRemoving { player, reason } => {
            let instance = host.borrow().instance(player);
            if let Some(instance) = instance {
                crate::textchat::on_player_removing(host, &instance);
            }
            fire_players_signal(lua, host, "PlayerRemoving", player, Some(reason))
        }
        NetworkEvent::RemoteEvent {
            remote,
            sender,
            args,
        } => {
            let (name, mut values) = match host.borrow().kind {
                ScriptContextKind::Server => ("OnServerEvent", player_first(lua, host, sender)?),
                _ => ("OnClientEvent", Vec::new()),
            };
            values.extend(remote_args_to_values(lua, host, &args)?);
            signal_api::fire_named(lua, host, remote, name, values)
        }
        NetworkEvent::RemoteInvocation {
            call,
            remote,
            sender,
            args,
        } => dispatch_invocation(lua, host, call, remote, sender, args),
        NetworkEvent::RemoteResult { call, result } => dispatch_result(lua, host, call, result),
        NetworkEvent::ChatSend {
            channel,
            sender,
            message,
        } => crate::textchat::server_receive(lua, host, channel, sender, message),
        NetworkEvent::ChatReceived { message } => {
            crate::textchat::client_receive(lua, host, message)
        }
    }
}

fn fire_players_signal(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    name: &str,
    player: Ref,
    reason: Option<u32>,
) -> Result<(), ScriptError> {
    let data_model = host.borrow().data_model.clone();
    let Some(players) = data_model.find_service("Players")? else {
        return Ok(());
    };
    let mut values = player_first(lua, host, Some(player))?;
    if let Some(reason) = reason {
        values.push(enum_item_value(lua, host, "PlayerExitReason", reason)?);
    }
    signal_api::fire_named(lua, host, players.referent(), name, values)
}

/// Removes a player from the server tree for `Player:Kick`.
///
/// Used when the host has no network transport that can disconnect the peer:
/// the documented `PlayerRemoving(player, Enum.PlayerExitReason.CreatorKick)`
/// signal fires and the player leaves the tree.
pub(crate) fn remove_player_for_kick(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    player: &rbx_dom::Instance,
) -> Result<(), ScriptError> {
    fire_players_signal(lua, host, "PlayerRemoving", player.referent(), Some(2))?;
    let _ = player.destroy();
    Ok(())
}

fn player_first(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    player: Option<Ref>,
) -> Result<Vec<Value>, ScriptError> {
    match player.and_then(|player| host.borrow().instance(player)) {
        Some(player) => Ok(vec![Value::UserData(instance_api::instance_value(
            lua, host, &player,
        )?)]),
        None => Ok(vec![Value::Nil]),
    }
}

fn dispatch_invocation(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    call: RemoteCall,
    remote: Ref,
    sender: Option<Ref>,
    args: RemoteArgs,
) -> Result<(), ScriptError> {
    let side = host.borrow().kind;
    let callback = {
        let state = host.borrow();
        match side {
            ScriptContextKind::Server => state.on_server_invoke.get(&remote).cloned(),
            ScriptContextKind::Client => state.on_client_invoke.get(&remote).cloned(),
            ScriptContextKind::Plugin => None,
        }
    };
    let Some(callback) = callback else {
        respond_to_remote(
            host,
            call,
            Err("the remote function has no callback".to_owned()),
        );
        return Ok(());
    };
    let mut start = vec![Value::Function(callback)];
    if side == ScriptContextKind::Server {
        start.extend(player_first(lua, host, sender)?);
    }
    start.extend(remote_args_to_values(lua, host, &args)?);
    let depth = {
        let state = host.borrow();
        next_depth(&state)?
    };
    let thread = create_function_thread(lua, host, start, depth, None, false, None, Vec::new())?;
    if let Some(record) = host.borrow_mut().threads.get_mut(&thread) {
        record.remote_response = Some(RemoteResponse { call });
    }
    resume_thread(lua, host, thread, MultiValue::new(), None)
}

fn dispatch_result(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    call: RemoteCall,
    result: Result<RemoteArgs, String>,
) -> Result<(), ScriptError> {
    let thread = host.borrow_mut().remote_calls.remove(&call.get());
    let Some(thread) = thread else {
        return Ok(());
    };
    match result {
        Ok(args) => {
            let values = remote_args_to_values(lua, host, &args)?;
            resume_thread(lua, host, thread, MultiValue::from_vec(values), None)
        }
        Err(message) => {
            let error = Value::String(lua.create_string(message)?);
            resume_thread(lua, host, thread, MultiValue::new(), Some(error))
        }
    }
}

/// Sends a callback's answer through the installed service.
pub(crate) fn respond_to_remote(
    host: &Rc<RefCell<HostState>>,
    call: RemoteCall,
    result: Result<RemoteArgs, String>,
) {
    if let Some(service) = service(host) {
        let _ = service.borrow_mut().respond(call, result);
    }
}

/// Parks a thread that yielded on a remote-function result.
pub(crate) fn park_remote_call(host: &Rc<RefCell<HostState>>, thread: u64, token: u64) {
    host.borrow_mut().remote_calls.insert(token, thread);
}

/// Drops a parked call when its thread is cancelled or replaced.
pub(crate) fn forget_remote_call(host: &Rc<RefCell<HostState>>, thread: u64) {
    host.borrow_mut()
        .remote_calls
        .retain(|_, parked| *parked != thread);
}

// -- Script-facing methods -------------------------------------------------

/// Installs the remote methods and returns the two yield-begin helpers used by
/// the Lua prelude wrappers.
pub(crate) fn install(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<(Function, Function), ScriptError> {
    let fire_server = make_fire(lua, host)?;
    let fire_client = make_fire_client(lua, host)?;
    let fire_all = make_fire_all(lua, host)?;
    let invoke_server_begin = make_invoke_server_begin(lua, host)?;
    let invoke_client_begin = make_invoke_client_begin(lua, host)?;
    let get_players = make_get_players(lua, host)?;
    let get_player_from_character = make_get_player_from_character(lua, host)?;
    let get_player_by_user_id = make_get_player_by_user_id(lua, host)?;
    let create_from_user_id = make_create_humanoid_model(lua, host, false)?;
    let create_from_description = make_create_humanoid_model(lua, host, true)?;
    {
        let mut state = host.borrow_mut();
        state
            .functions
            .net_methods
            .insert("FireServer", fire_server);
        state
            .functions
            .net_methods
            .insert("FireClient", fire_client);
        state
            .functions
            .net_methods
            .insert("FireAllClients", fire_all);
        state
            .functions
            .net_methods
            .insert("GetPlayers", get_players);
        state
            .functions
            .net_methods
            .insert("GetPlayerFromCharacter", get_player_from_character);
        state
            .functions
            .net_methods
            .insert("GetPlayerByUserId", get_player_by_user_id);
        state
            .functions
            .net_methods
            .insert("CreateHumanoidModelFromUserIdAsync", create_from_user_id);
        state.functions.net_methods.insert(
            "CreateHumanoidModelFromDescriptionAsync",
            create_from_description,
        );
    }
    Ok((invoke_server_begin, invoke_client_begin))
}

/// Requires the receiver of a `Players` method.
fn players_of(this: &AnyUserData, member: &str) -> mlua::Result<rbx_dom::Instance> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects a Players instance")))?;
    if data.instance.class_name() != "Players" {
        return Err(mlua::Error::RuntimeError(format!(
            "{member} is a Players method"
        )));
    }
    Ok(data.instance.clone())
}

/// The `Player` children of a `Players` instance, in join order.
fn player_children(players: &rbx_dom::Instance) -> Vec<rbx_dom::Instance> {
    players
        .children()
        .into_iter()
        .filter(|child| child.class_name() == "Player")
        .collect()
}

fn make_get_players(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<Function, ScriptError> {
    let host = Rc::clone(host);
    Ok(lua.create_function(move |lua, this: AnyUserData| {
        let players = players_of(&this, "GetPlayers")?;
        let table = lua.create_table()?;
        for (index, player) in player_children(&players).into_iter().enumerate() {
            table.raw_set(
                index + 1,
                Value::UserData(instance_api::instance_value(lua, &host, &player)?),
            )?;
        }
        Ok(table)
    })?)
}

fn make_get_player_from_character(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<Function, ScriptError> {
    let host = Rc::clone(host);
    Ok(lua.create_function(
        move |lua, (this, character): (AnyUserData, Value)| {
            let players = players_of(&this, "GetPlayerFromCharacter")?;
            let character = match character {
                Value::Nil => return Ok(Value::Nil),
                Value::UserData(userdata) if userdata.is::<InstanceData>() => {
                    userdata.borrow::<InstanceData>()?.instance.referent()
                }
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to 'GetPlayerFromCharacter' (Instance expected, got {})",
                        other.type_name()
                    )));
                }
            };
            for player in player_children(&players) {
                if player.get_property("Character") == Some(Variant::Ref(Some(character))) {
                    return Ok(Value::UserData(instance_api::instance_value(
                        lua, &host, &player,
                    )?));
                }
            }
            Ok(Value::Nil)
        },
    )?)
}

fn make_get_player_by_user_id(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<Function, ScriptError> {
    let host = Rc::clone(host);
    Ok(
        lua.create_function(move |lua, (this, user_id): (AnyUserData, Value)| {
            let players = players_of(&this, "GetPlayerByUserId")?;
            let user_id = match user_id {
                Value::Integer(value) => value,
                Value::Number(value) if value.is_finite() && value.fract() == 0.0 => value as i64,
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "invalid argument #1 to 'GetPlayerByUserId' (number expected, got {})",
                        other.type_name()
                    )));
                }
            };
            for player in player_children(&players) {
                if player.get_property("UserId") == Some(Variant::Int64(user_id)) {
                    return Ok(Value::UserData(instance_api::instance_value(
                        lua, &host, &player,
                    )?));
                }
            }
            Ok(Value::Nil)
        })?,
    )
}

/// Creates the detached rig behind `Players`' avatar model APIs.
///
/// The host's avatar layer resolves the user's appearance when it is
/// available; the description form reads the supplied `HumanoidDescription`.
fn make_create_humanoid_model(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
    from_description: bool,
) -> Result<Function, ScriptError> {
    let host = Rc::clone(host);
    Ok(lua.create_function(move |lua, args: MultiValue| {
        let this = args
            .front()
            .ok_or_else(|| mlua::Error::RuntimeError("missing Players receiver".to_owned()))?;
        let this = match this {
            Value::UserData(userdata) => userdata.clone(),
            _ => {
                return Err(mlua::Error::RuntimeError(
                    "avatar model API expects a Players receiver".to_owned(),
                ));
            }
        };
        let _players = players_of(&this, "CreateHumanoidModel")?;
        let service = host.borrow().character.clone();
        let Some(service) = service else {
            return Ok(Value::Nil);
        };
        let created = if from_description {
            let description = match args.get(1) {
                Some(Value::UserData(userdata)) if userdata.is::<InstanceData>() => {
                    userdata.borrow::<InstanceData>()?.instance.clone()
                }
                _ => {
                    return Err(mlua::Error::RuntimeError(
                        "CreateHumanoidModelFromDescriptionAsync expects a HumanoidDescription"
                            .to_owned(),
                    ));
                }
            };
            if description.class_name() != "HumanoidDescription" {
                return Err(mlua::Error::RuntimeError(
                    "CreateHumanoidModelFromDescriptionAsync expects a HumanoidDescription"
                        .to_owned(),
                ));
            }
            let rig_type = match args.get(2) {
                Some(Value::UserData(userdata)) if userdata.is::<enum_api::EnumItemData>() => {
                    userdata.borrow::<enum_api::EnumItemData>()?.value
                }
                _ => 1,
            };
            let fields = crate::humanoid_api::read_fields(&description).map_err(|error| {
                mlua::Error::RuntimeError(format!("CreateHumanoidModel failed: {error:?}"))
            })?;
            service
                .borrow_mut()
                .players_create_humanoid_model(&fields, rig_type)
        } else {
            let user_id = match args.get(1) {
                Some(Value::Integer(value)) => *value,
                Some(Value::Number(value)) if value.is_finite() && value.fract() == 0.0 => {
                    *value as i64
                }
                other => {
                    return Err(mlua::Error::RuntimeError(format!(
                        "CreateHumanoidModelFromUserIdAsync expects a user id, got {}",
                        other.map_or("nil", |value| value.type_name())
                    )));
                }
            };
            let fetched = service
                .borrow_mut()
                .players_create_humanoid_model_from_user_id(user_id);
            // The offline host may not have an avatar fetcher. The description
            // path builds the same default rig from local data, so the inspect
            // preview still opens instead of surfacing a fetch failure.
            match fetched {
                Err(_) => service.borrow_mut().players_create_humanoid_model(
                    &crate::character::DescriptionFields::default(),
                    1,
                ),
                other => other,
            }
        };
        let referent = match created {
            Ok(Some(referent)) => referent,
            Ok(None) => return Ok(Value::Nil),
            Err(error) => {
                return Err(mlua::Error::RuntimeError(format!(
                    "CreateHumanoidModel failed: {error:?}"
                )));
            }
        };
        let Some(instance) = host.borrow().instance(referent) else {
            return Ok(Value::Nil);
        };
        Ok(Value::UserData(instance_api::instance_value(
            lua, &host, &instance,
        )?))
    })?)
}

fn remote_of(this: &AnyUserData, member: &str) -> mlua::Result<(Ref, String)> {
    let data = this
        .borrow::<InstanceData>()
        .map_err(|_| mlua::Error::RuntimeError(format!("{member} expects an Instance")))?;
    Ok((
        data.instance.referent(),
        data.instance.class_name().to_owned(),
    ))
}

fn make_fire(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<Function, ScriptError> {
    let host = Rc::clone(host);
    Ok(
        lua.create_function(move |lua, (this, args): (AnyUserData, MultiValue)| {
            let (remote, class) = remote_of(&this, "FireServer")?;
            if class != "RemoteEvent" && class != "UnreliableRemoteEvent" {
                return Err(mlua::Error::RuntimeError(format!(
                    "FireServer is not a valid member of {class}"
                )));
            }
            if host.borrow().kind != ScriptContextKind::Client {
                return Err(mlua::Error::from(ScriptError::WrongContext(
                    "FireServer can only be called from the client",
                )));
            }
            let reliable = class == "RemoteEvent";
            let args = values_to_remote(lua, &host, args)?;
            let service = service(&host).ok_or(ScriptError::Network(NetworkError::NoService))?;
            service
                .borrow_mut()
                .fire_server(remote, args, reliable)
                .map_err(ScriptError::Network)
                .lua()?;
            Ok(())
        })?,
    )
}

fn make_fire_client(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<Function, ScriptError> {
    let host = Rc::clone(host);
    Ok(
        lua.create_function(move |lua, (this, args): (AnyUserData, MultiValue)| {
            let (remote, class) = remote_of(&this, "FireClient")?;
            if class != "RemoteEvent" && class != "UnreliableRemoteEvent" {
                return Err(mlua::Error::RuntimeError(format!(
                    "FireClient is not a valid member of {class}"
                )));
            }
            if host.borrow().kind != ScriptContextKind::Server {
                return Err(mlua::Error::from(ScriptError::WrongContext(
                    "FireClient can only be called from the server",
                )));
            }
            let mut args = args.into_iter();
            let player = args.next().unwrap_or(Value::Nil);
            let player = expect_player(&host, &player, "FireClient", 1)?;
            let tuple = values_to_remote(lua, &host, args)?;
            let service = service(&host).ok_or(ScriptError::Network(NetworkError::NoService))?;
            service
                .borrow_mut()
                .fire_client(player, remote, tuple, class == "RemoteEvent")
                .map_err(ScriptError::Network)
                .lua()?;
            Ok(())
        })?,
    )
}

fn make_fire_all(lua: &Lua, host: &Rc<RefCell<HostState>>) -> Result<Function, ScriptError> {
    let host = Rc::clone(host);
    Ok(
        lua.create_function(move |lua, (this, args): (AnyUserData, MultiValue)| {
            let (remote, class) = remote_of(&this, "FireAllClients")?;
            if class != "RemoteEvent" && class != "UnreliableRemoteEvent" {
                return Err(mlua::Error::RuntimeError(format!(
                    "FireAllClients is not a valid member of {class}"
                )));
            }
            if host.borrow().kind != ScriptContextKind::Server {
                return Err(mlua::Error::from(ScriptError::WrongContext(
                    "FireAllClients can only be called from the server",
                )));
            }
            let tuple = values_to_remote(lua, &host, args)?;
            let service = service(&host).ok_or(ScriptError::Network(NetworkError::NoService))?;
            service
                .borrow_mut()
                .fire_all_clients(remote, tuple, class == "RemoteEvent")
                .map_err(ScriptError::Network)
                .lua()?;
            Ok(())
        })?,
    )
}

fn make_invoke_server_begin(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<Function, ScriptError> {
    let host = Rc::clone(host);
    Ok(
        lua.create_function(move |lua, (this, args): (AnyUserData, MultiValue)| {
            let (remote, class) = remote_of(&this, "InvokeServer")?;
            if class != "RemoteFunction" {
                return Err(mlua::Error::RuntimeError(format!(
                    "InvokeServer is not a valid member of {class}"
                )));
            }
            if host.borrow().kind != ScriptContextKind::Client {
                return Err(mlua::Error::from(ScriptError::WrongContext(
                    "InvokeServer can only be called from the client",
                )));
            }
            let tuple = values_to_remote(lua, &host, args)?;
            let service = service(&host).ok_or(ScriptError::Network(NetworkError::NoService))?;
            let call = service
                .borrow_mut()
                .invoke_server(remote, tuple)
                .map_err(ScriptError::Network)
                .lua()?;
            Ok(Value::Integer(call.get() as i64))
        })?,
    )
}

fn make_invoke_client_begin(
    lua: &Lua,
    host: &Rc<RefCell<HostState>>,
) -> Result<Function, ScriptError> {
    let host = Rc::clone(host);
    Ok(
        lua.create_function(move |lua, (this, args): (AnyUserData, MultiValue)| {
            let (remote, class) = remote_of(&this, "InvokeClient")?;
            if class != "RemoteFunction" {
                return Err(mlua::Error::RuntimeError(format!(
                    "InvokeClient is not a valid member of {class}"
                )));
            }
            if host.borrow().kind != ScriptContextKind::Server {
                return Err(mlua::Error::from(ScriptError::WrongContext(
                    "InvokeClient can only be called from the server",
                )));
            }
            let mut args = args.into_iter();
            let player = args.next().unwrap_or(Value::Nil);
            let player = expect_player(&host, &player, "InvokeClient", 1)?;
            let tuple = values_to_remote(lua, &host, args)?;
            let service = service(&host).ok_or(ScriptError::Network(NetworkError::NoService))?;
            let call = service
                .borrow_mut()
                .invoke_client(player, remote, tuple)
                .map_err(ScriptError::Network)
                .lua()?;
            Ok(Value::Integer(call.get() as i64))
        })?,
    )
}

fn expect_player(
    host: &Rc<RefCell<HostState>>,
    value: &Value,
    member: &'static str,
    position: usize,
) -> Result<Ref, ScriptError> {
    if let Value::UserData(userdata) = value
        && userdata.is::<InstanceData>()
    {
        let data = userdata.borrow::<InstanceData>()?;
        let class = data.instance.class_name();
        let is_player = class == "Player" || host.borrow().metadata.inherits(class, "Player");
        if is_player {
            return Ok(data.instance.referent());
        }
    }
    Err(ScriptError::InvalidArgument {
        member,
        position,
        expected: "Player",
    })
}

/// Handles the `remote_call` resumption marker. The token was returned by the
/// begin helper and is parked with the yielding thread.
pub(crate) fn handle_remote_yield(host: &Rc<RefCell<HostState>>, thread: u64, payload: &[Value]) {
    let Some(token) = payload.first().and_then(|value| match value {
        Value::Integer(token) if *token >= 0 => Some(*token as u64),
        _ => None,
    }) else {
        return;
    };
    park_remote_call(host, thread, token);
}

/// Removes the socket-style callback state when a script is torn down.
pub(crate) fn cancel_thread(host: &Rc<RefCell<HostState>>, thread: u64) {
    forget_remote_call(host, thread);
}
