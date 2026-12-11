//! The remote-event and remote-function service: queues, limits and the host
//! boundary.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use rbx_raknet::Reliability;
use rbx_variant::Ref;

use crate::roblox::join::JoinSchema;

use super::{
    RemoteArgs, RemoteCodec, RemoteError, RemoteInstance, RemoteInstances, RemoteKind, RemoteLane,
    RemoteLimits, RemotePayload, RemoteRole,
};

/// The token a host uses to answer a delivered invocation.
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

/// One typed notification for the host.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RemoteDelivery {
    /// A remote event arrived, in arrival order.
    Event {
        /// The remote instance in this peer's tree.
        remote: Ref,
        /// The sending player id on the server; `None` on a client.
        sender: Option<i64>,
        /// Whether the enclosing RakNet message was reliable.
        reliable: bool,
        /// The argument tuple.
        args: RemoteArgs,
    },
    /// A remote function was invoked on this context.
    Invocation {
        /// The token the host must answer through
        /// [`RemoteBoundary::respond`].
        call: RemoteCall,
        /// The remote instance in this peer's tree.
        remote: Ref,
        /// The invoking player id on the server; `None` on a client.
        sender: Option<i64>,
        /// The argument tuple.
        args: RemoteArgs,
    },
    /// A remote function this context invoked completed.
    Result {
        /// The token the host got from `invoke_server` or `invoke_client`.
        call: RemoteCall,
        /// The callback's return tuple, or its error text.
        result: Result<RemoteArgs, String>,
    },
}

/// Why the service dropped a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscardReason {
    /// The missing-handler queue reached its count or byte bound.
    QueueFull,
    /// No handler was connected and the lane does not queue.
    NoHandler,
    /// An unreliable message met an empty rate bucket.
    RateLimited,
    /// The remote instance has no replica in this peer's tree.
    UnknownInstance,
    /// A response named a call that is no longer pending.
    UnknownCall,
    /// The event belongs to the other connection direction.
    WrongDirection,
}

impl fmt::Display for DiscardReason {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::QueueFull => "missing-handler queue is full",
            Self::NoHandler => "no handler is connected",
            Self::RateLimited => "rate limit",
            Self::UnknownInstance => "unknown remote instance",
            Self::UnknownCall => "unknown call id",
            Self::WrongDirection => "wrong direction",
        })
    }
}

/// A logged discard the host may surface or ignore.
///
/// The reliable-queue overflow text is the canonical `Remote event invocation
/// discarded` message from `net-replication.md` section 3.8.3.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RemoteWarning {
    /// A remote event was dropped.
    EventDiscarded {
        /// The remote instance, when it was resolved.
        remote: Option<Ref>,
        /// Why it was dropped.
        reason: DiscardReason,
    },
    /// A remote function invocation was dropped.
    InvocationDiscarded {
        /// The remote instance, when it was resolved.
        remote: Option<Ref>,
        /// Why it was dropped.
        reason: DiscardReason,
    },
    /// A response to an unknown or cancelled call was dropped.
    CallDiscarded {
        /// The remote instance, when it was resolved.
        remote: Option<Ref>,
        /// Why it was dropped.
        reason: DiscardReason,
    },
}

impl fmt::Display for RemoteWarning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EventDiscarded { reason, .. } => {
                write!(formatter, "Remote event discarded ({reason})")
            }
            Self::InvocationDiscarded { reason, .. } => {
                write!(formatter, "Remote event invocation discarded ({reason})")
            }
            Self::CallDiscarded { reason, .. } => {
                write!(formatter, "Remote call response discarded ({reason})")
            }
        }
    }
}

/// One encoded body the session must send at its frame send point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingRemote {
    /// Whether the body travels on the reliable-ordered lane.
    pub reliable: bool,
    /// The `0x07` body, without the chain id.
    pub body: Vec<u8>,
}

/// The script-facing half of the remote layer.
///
/// A player adapts `rbx-script::NetworkService` to this trait. Every argument
/// and event is typed ([`RemoteArgs`], [`RemoteInstance`], [`Ref`]); no wire
/// tag, referent or encoded body appears here. [`RemoteService`] implements
/// it.
pub trait RemoteBoundary {
    /// Which side this service belongs to.
    fn role(&self) -> RemoteRole;

    /// Fires a remote event at the server from a client.
    fn fire_server(&mut self, remote: RemoteInstance, args: RemoteArgs) -> Result<(), RemoteError>;

    /// Fires a remote event at one client from the server.
    fn fire_client(
        &mut self,
        player: Ref,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<(), RemoteError>;

    /// Fires a remote event at every connected client from the server.
    fn fire_all_clients(
        &mut self,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<(), RemoteError>;

    /// Invokes a server callback from a client and returns the caller token.
    fn invoke_server(
        &mut self,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<RemoteCall, RemoteError>;

    /// Invokes a client callback from the server and returns the caller token.
    fn invoke_client(
        &mut self,
        player: Ref,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<RemoteCall, RemoteError>;

    /// Answers an invocation delivered as [`RemoteDelivery::Invocation`].
    fn respond(
        &mut self,
        call: RemoteCall,
        result: Result<RemoteArgs, String>,
    ) -> Result<(), RemoteError>;

    /// Registers or unregisters a remote-event handler.
    fn set_event_handler(
        &mut self,
        remote: RemoteInstance,
        connected: bool,
    ) -> Result<(), RemoteError>;

    /// Marks whether a remote function has a callback on this side.
    fn set_function_ready(
        &mut self,
        remote: RemoteInstance,
        ready: bool,
    ) -> Result<(), RemoteError>;

    /// Takes the deliveries received since the previous call, in order.
    fn take_events(&mut self) -> Vec<RemoteDelivery>;

    /// Takes the discards logged since the previous call.
    fn take_warnings(&mut self) -> Vec<RemoteWarning>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RateClass {
    Event,
    Unreliable,
    Function,
    Unlimited,
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    last_ms: u64,
    started: bool,
}

impl Bucket {
    const fn new() -> Self {
        Self {
            tokens: 0.0,
            last_ms: 0,
            started: false,
        }
    }

    fn allow(&mut self, now_ms: u64, rate: u32, burst: u32) -> bool {
        if !self.started {
            self.started = true;
            self.last_ms = now_ms;
            self.tokens = f64::from(burst);
        } else {
            let elapsed = now_ms.saturating_sub(self.last_ms);
            self.tokens =
                (self.tokens + elapsed as f64 * f64::from(rate) / 1_000.0).min(f64::from(burst));
            self.last_ms = now_ms;
        }
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// A FIFO with the section 3.11 count and byte bounds.
#[derive(Debug)]
struct BoundedQueue<T> {
    entries: VecDeque<(T, usize)>,
    bytes: usize,
}

impl<T> Default for BoundedQueue<T> {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
        }
    }
}

impl<T> BoundedQueue<T> {
    fn push(&mut self, item: T, size: usize, limits: &RemoteLimits) -> bool {
        if self.entries.len() >= limits.queue_messages
            || self.bytes.saturating_add(size) > limits.queue_bytes
        {
            return false;
        }
        self.entries.push_back((item, size));
        self.bytes += size;
        true
    }

    fn take(&mut self) -> VecDeque<(T, usize)> {
        self.bytes = 0;
        std::mem::take(&mut self.entries)
    }
}

#[derive(Debug)]
struct QueuedEvent {
    reliable: bool,
    args: RemoteArgs,
}

#[derive(Debug)]
struct QueuedInvocation {
    call_id: i32,
    args: RemoteArgs,
}

#[derive(Debug)]
struct QueuedOutgoing {
    remote: Ref,
    reliable: bool,
    rate: RateClass,
    body: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
struct PendingCall {
    token: RemoteCall,
}

/// One connection's remote-event and remote-function state.
///
/// Create it with a [`RemoteRole`], install the decoded join schema and an
/// instance map with [`RemoteService::enable`], then:
///
/// 1. deliver received `0x07` bodies with [`RemoteService::receive_item`];
/// 2. take the typed results with [`RemoteService::take_events`];
/// 3. call [`RemoteService::take_outgoing`] at the frame's send point and
///    hand each body to the session, which wraps it in a `0x83` chain.
pub struct RemoteService {
    role: RemoteRole,
    limits: RemoteLimits,
    schema: Option<JoinSchema>,
    instances: Option<Box<dyn RemoteInstances>>,
    local_player: Option<Ref>,
    outgoing_codec: RemoteCodec,
    incoming_codec: RemoteCodec,
    deliveries: Vec<RemoteDelivery>,
    warnings: Vec<RemoteWarning>,
    event_handlers: HashSet<Ref>,
    function_ready: HashSet<Ref>,
    event_queues: HashMap<(Ref, Option<i64>), BoundedQueue<QueuedEvent>>,
    invocation_queues: HashMap<(Ref, Option<i64>), BoundedQueue<QueuedInvocation>>,
    pending_invocations: HashMap<RemoteCall, (Ref, i32)>,
    pending_calls: HashMap<(Ref, i32), PendingCall>,
    next_token: u64,
    next_call_id: i32,
    outgoing_events: VecDeque<QueuedOutgoing>,
    outgoing_functions: VecDeque<QueuedOutgoing>,
    outgoing_unreliable: VecDeque<QueuedOutgoing>,
    event_bucket: Bucket,
    unreliable_bucket: Bucket,
    function_bucket: Bucket,
}

impl RemoteService {
    /// Creates an empty service.
    pub fn new(role: RemoteRole, limits: RemoteLimits) -> Self {
        Self {
            role,
            limits,
            schema: None,
            instances: None,
            local_player: None,
            outgoing_codec: RemoteCodec::new(),
            incoming_codec: RemoteCodec::new(),
            deliveries: Vec::new(),
            warnings: Vec::new(),
            event_handlers: HashSet::new(),
            function_ready: HashSet::new(),
            event_queues: HashMap::new(),
            invocation_queues: HashMap::new(),
            pending_invocations: HashMap::new(),
            pending_calls: HashMap::new(),
            next_token: 1,
            next_call_id: 1,
            outgoing_events: VecDeque::new(),
            outgoing_functions: VecDeque::new(),
            outgoing_unreliable: VecDeque::new(),
            event_bucket: Bucket::new(),
            unreliable_bucket: Bucket::new(),
            function_bucket: Bucket::new(),
        }
    }

    /// This service's side.
    pub fn role(&self) -> RemoteRole {
        self.role
    }

    /// The configured limits.
    pub const fn limits(&self) -> RemoteLimits {
        self.limits
    }

    /// Installs the decoded join schema, the instance map and (on a client)
    /// the local `Player` reference.
    ///
    /// Pending queues and calls are dropped because the ids they used belong
    /// to the previous schema. Handler registrations stay.
    pub fn enable(
        &mut self,
        schema: JoinSchema,
        instances: Box<dyn RemoteInstances>,
        local_player: Option<Ref>,
    ) {
        self.schema = Some(schema);
        self.instances = Some(instances);
        self.local_player = local_player;
        self.outgoing_codec.clear();
        self.incoming_codec.clear();
        self.event_queues.clear();
        self.invocation_queues.clear();
        self.pending_invocations.clear();
        self.pending_calls.clear();
        self.outgoing_events.clear();
        self.outgoing_functions.clear();
        self.outgoing_unreliable.clear();
        self.deliveries.clear();
    }

    /// True once [`RemoteService::enable`] ran.
    pub fn is_enabled(&self) -> bool {
        self.schema.is_some() && self.instances.is_some()
    }

    /// Replaces the local `Player` reference a client writes into
    /// `RemoteOnInvokeServer`.
    pub fn set_local_player(&mut self, player: Option<Ref>) {
        self.local_player = player;
    }

    /// The local `Player` reference, if one is set.
    pub const fn local_player(&self) -> Option<Ref> {
        self.local_player
    }

    /// True when `call` is still waiting for a response.
    pub fn has_pending_call(&self, call: RemoteCall) -> bool {
        self.pending_calls
            .values()
            .any(|pending| pending.token == call)
    }

    /// Delivers one received `0x07` body, applying the missing-handler rules.
    ///
    /// `sender` is the verified player id on a server and `None` on a client.
    /// `reliability` is the enclosing RakNet frame's class: the two unreliable
    /// classes select the unreliable lane, everything else the reliable lane.
    ///
    /// # Errors
    ///
    /// Returns a typed decode error for a malformed body and
    /// [`RemoteError::NotConfigured`] before [`RemoteService::enable`].
    pub fn receive_item(
        &mut self,
        reliability: Reliability,
        sender: Option<i64>,
        body: &[u8],
    ) -> Result<(), RemoteError> {
        let reliable = !matches!(
            reliability,
            Reliability::Unreliable | Reliability::UnreliableSequenced
        );
        let decoded = {
            let schema = self.schema.as_ref().ok_or(RemoteError::NotConfigured)?;
            let instances = self
                .instances
                .as_deref()
                .ok_or(RemoteError::NotConfigured)?;
            self.incoming_codec
                .decode(schema, self.role, body, instances, &self.limits)?
        };
        let resolved = self
            .instances
            .as_deref()
            .and_then(|instances| instances.resolve(decoded.remote));
        let Some(remote) = resolved else {
            let warning = match &decoded.payload {
                RemotePayload::Event(_) => RemoteWarning::EventDiscarded {
                    remote: None,
                    reason: DiscardReason::UnknownInstance,
                },
                RemotePayload::InvokeServer { .. } | RemotePayload::InvokeClient { .. } => {
                    RemoteWarning::InvocationDiscarded {
                        remote: None,
                        reason: DiscardReason::UnknownInstance,
                    }
                }
                RemotePayload::InvokeSuccess { .. } | RemotePayload::InvokeError { .. } => {
                    RemoteWarning::CallDiscarded {
                        remote: None,
                        reason: DiscardReason::UnknownInstance,
                    }
                }
            };
            self.warnings.push(warning);
            return Ok(());
        };
        let size = body.len();
        match decoded.payload {
            RemotePayload::Event(args) => {
                self.deliver_event(remote, sender, reliable, args, size);
            }
            RemotePayload::InvokeServer { call_id, args, .. }
            | RemotePayload::InvokeClient { call_id, args } => {
                if self.function_ready.contains(&remote) {
                    self.start_invocation(remote, sender, call_id, args);
                } else {
                    let limits = self.limits;
                    let queue = self.invocation_queues.entry((remote, sender)).or_default();
                    if !queue.push(QueuedInvocation { call_id, args }, size, &limits) {
                        self.warnings.push(RemoteWarning::InvocationDiscarded {
                            remote: Some(remote),
                            reason: DiscardReason::QueueFull,
                        });
                    }
                }
            }
            RemotePayload::InvokeSuccess { call_id, values } => {
                self.finish_call(remote, call_id, Ok(values));
            }
            RemotePayload::InvokeError { call_id, message } => {
                self.finish_call(remote, call_id, Err(message));
            }
        }
        Ok(())
    }

    /// Takes the outgoing bodies that the rate buckets currently allow.
    ///
    /// A reliable event or function that the bucket holds back stays queued
    /// in its original position, so the order is preserved (section 3.11). An
    /// unreliable message that the bucket holds back is dropped, because the
    /// lane promises no delay.
    pub fn take_outgoing(&mut self, now_ms: u64) -> Vec<OutgoingRemote> {
        let mut out = Vec::new();
        let client = self.role == RemoteRole::Client;
        let limits = self.limits;

        let mut events = std::mem::take(&mut self.outgoing_events);
        while let Some(item) = events.pop_front() {
            if client
                && item.rate == RateClass::Event
                && !self.event_bucket.allow(
                    now_ms,
                    limits.messages_per_second,
                    limits.message_burst,
                )
            {
                events.push_front(item);
                break;
            }
            out.push(OutgoingRemote {
                reliable: item.reliable,
                body: item.body,
            });
        }
        self.outgoing_events = events;

        let mut functions = std::mem::take(&mut self.outgoing_functions);
        while let Some(item) = functions.pop_front() {
            if client
                && item.rate == RateClass::Function
                && !self.function_bucket.allow(
                    now_ms,
                    limits.messages_per_second,
                    limits.message_burst,
                )
            {
                functions.push_front(item);
                break;
            }
            out.push(OutgoingRemote {
                reliable: item.reliable,
                body: item.body,
            });
        }
        self.outgoing_functions = functions;

        let mut unreliable = std::mem::take(&mut self.outgoing_unreliable);
        while let Some(item) = unreliable.pop_front() {
            if client
                && item.rate == RateClass::Unreliable
                && !self.unreliable_bucket.allow(
                    now_ms,
                    limits.messages_per_second,
                    limits.message_burst,
                )
            {
                self.warnings.push(RemoteWarning::EventDiscarded {
                    remote: Some(item.remote),
                    reason: DiscardReason::RateLimited,
                });
                continue;
            }
            out.push(OutgoingRemote {
                reliable: item.reliable,
                body: item.body,
            });
        }
        self.outgoing_unreliable = unreliable;
        out
    }

    /// Takes the deliveries received since the previous call.
    pub fn take_events(&mut self) -> Vec<RemoteDelivery> {
        std::mem::take(&mut self.deliveries)
    }

    /// Takes the discards logged since the previous call.
    pub fn take_warnings(&mut self) -> Vec<RemoteWarning> {
        std::mem::take(&mut self.warnings)
    }

    /// Fails every pending call and clears the connection's queues.
    ///
    /// The session calls this when the transport closes; the caller gets a
    /// [`RemoteDelivery::Result`] with an error instead of a thread that never
    /// resumes.
    pub fn disconnect(&mut self) {
        let message = "the remote peer disconnected".to_owned();
        for (_, pending) in self.pending_calls.drain() {
            self.deliveries.push(RemoteDelivery::Result {
                call: pending.token,
                result: Err(message.clone()),
            });
        }
        self.pending_invocations.clear();
        self.event_queues.clear();
        self.invocation_queues.clear();
        self.outgoing_events.clear();
        self.outgoing_functions.clear();
        self.outgoing_unreliable.clear();
        self.event_handlers.clear();
        self.function_ready.clear();
    }

    fn deliver_event(
        &mut self,
        remote: Ref,
        sender: Option<i64>,
        reliable: bool,
        args: RemoteArgs,
        size: usize,
    ) {
        if self.event_handlers.contains(&remote) {
            self.deliveries.push(RemoteDelivery::Event {
                remote,
                sender,
                reliable,
                args,
            });
            return;
        }
        if !reliable {
            self.warnings.push(RemoteWarning::EventDiscarded {
                remote: Some(remote),
                reason: DiscardReason::NoHandler,
            });
            return;
        }
        let limits = self.limits;
        let queue = self.event_queues.entry((remote, sender)).or_default();
        if !queue.push(QueuedEvent { reliable, args }, size, &limits) {
            self.warnings.push(RemoteWarning::EventDiscarded {
                remote: Some(remote),
                reason: DiscardReason::QueueFull,
            });
        }
    }

    fn start_invocation(
        &mut self,
        remote: Ref,
        sender: Option<i64>,
        call_id: i32,
        args: RemoteArgs,
    ) {
        let token = RemoteCall::new(self.next_token);
        self.next_token = self.next_token.wrapping_add(1);
        self.pending_invocations.insert(token, (remote, call_id));
        self.deliveries.push(RemoteDelivery::Invocation {
            call: token,
            remote,
            sender,
            args,
        });
    }

    fn finish_call(&mut self, remote: Ref, call_id: i32, result: Result<RemoteArgs, String>) {
        if let Some(pending) = self.pending_calls.remove(&(remote, call_id)) {
            self.deliveries.push(RemoteDelivery::Result {
                call: pending.token,
                result,
            });
        } else {
            self.warnings.push(RemoteWarning::CallDiscarded {
                remote: Some(remote),
                reason: DiscardReason::UnknownCall,
            });
        }
    }

    fn next_call_id(&mut self) -> i32 {
        let id = self.next_call_id;
        self.next_call_id = self.next_call_id.wrapping_add(1).max(1);
        id
    }

    fn referent_for(&self, reference: Ref) -> Option<crate::roblox::messages::Referent> {
        self.instances
            .as_deref()
            .and_then(|instances| instances.referent_for(reference))
    }

    fn encode_and_queue(
        &mut self,
        remote: Ref,
        lane: RemoteLane,
        payload: &RemotePayload,
        rate: RateClass,
    ) -> Result<bool, RemoteError> {
        let Some(referent) = self.referent_for(remote) else {
            return Ok(false);
        };
        let body = {
            let schema = self.schema.as_ref().ok_or(RemoteError::NotConfigured)?;
            let instances = self
                .instances
                .as_deref()
                .ok_or(RemoteError::NotConfigured)?;
            self.outgoing_codec.encode(
                schema,
                self.role,
                lane,
                referent,
                payload,
                instances,
                &self.limits,
            )?
        };
        let item = QueuedOutgoing {
            remote,
            reliable: lane == RemoteLane::Reliable,
            rate,
            body,
        };
        match (lane, rate) {
            (RemoteLane::Unreliable, _) => self.outgoing_unreliable.push_back(item),
            (RemoteLane::Reliable, RateClass::Function) => {
                self.outgoing_functions.push_back(item);
            }
            (RemoteLane::Reliable, _) => self.outgoing_events.push_back(item),
        }
        Ok(true)
    }

    fn check_event_remote(
        &self,
        remote: RemoteInstance,
        method: &'static str,
    ) -> Result<RemoteLane, RemoteError> {
        match remote.kind {
            RemoteKind::Event => Ok(RemoteLane::Reliable),
            RemoteKind::UnreliableEvent => Ok(RemoteLane::Unreliable),
            RemoteKind::Function => Err(RemoteError::WrongContext(method)),
        }
    }
}

impl RemoteBoundary for RemoteService {
    fn role(&self) -> RemoteRole {
        self.role
    }

    fn fire_server(&mut self, remote: RemoteInstance, args: RemoteArgs) -> Result<(), RemoteError> {
        if self.role != RemoteRole::Client {
            return Err(RemoteError::WrongContext("FireServer"));
        }
        let lane = self.check_event_remote(remote, "FireServer")?;
        let rate = match lane {
            RemoteLane::Reliable => RateClass::Event,
            RemoteLane::Unreliable => RateClass::Unreliable,
        };
        self.encode_and_queue(remote.reference, lane, &RemotePayload::Event(args), rate)?;
        Ok(())
    }

    fn fire_client(
        &mut self,
        _player: Ref,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<(), RemoteError> {
        if self.role != RemoteRole::Server {
            return Err(RemoteError::WrongContext("FireClient"));
        }
        let lane = self.check_event_remote(remote, "FireClient")?;
        self.encode_and_queue(
            remote.reference,
            lane,
            &RemotePayload::Event(args),
            RateClass::Unlimited,
        )?;
        Ok(())
    }

    fn fire_all_clients(
        &mut self,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<(), RemoteError> {
        if self.role != RemoteRole::Server {
            return Err(RemoteError::WrongContext("FireAllClients"));
        }
        let lane = self.check_event_remote(remote, "FireAllClients")?;
        self.encode_and_queue(
            remote.reference,
            lane,
            &RemotePayload::Event(args),
            RateClass::Unlimited,
        )?;
        Ok(())
    }

    fn invoke_server(
        &mut self,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<RemoteCall, RemoteError> {
        if self.role != RemoteRole::Client {
            return Err(RemoteError::WrongContext("InvokeServer"));
        }
        if remote.kind != RemoteKind::Function {
            return Err(RemoteError::WrongContext("InvokeServer"));
        }
        let call_id = self.next_call_id();
        let token = RemoteCall::new(self.next_token);
        self.next_token = self.next_token.wrapping_add(1);
        let payload = RemotePayload::InvokeServer {
            call_id,
            player: self.local_player,
            args,
        };
        self.encode_and_queue(
            remote.reference,
            RemoteLane::Reliable,
            &payload,
            RateClass::Function,
        )?;
        self.pending_calls
            .insert((remote.reference, call_id), PendingCall { token });
        Ok(token)
    }

    fn invoke_client(
        &mut self,
        _player: Ref,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<RemoteCall, RemoteError> {
        if self.role != RemoteRole::Server {
            return Err(RemoteError::WrongContext("InvokeClient"));
        }
        if remote.kind != RemoteKind::Function {
            return Err(RemoteError::WrongContext("InvokeClient"));
        }
        let call_id = self.next_call_id();
        let token = RemoteCall::new(self.next_token);
        self.next_token = self.next_token.wrapping_add(1);
        let payload = RemotePayload::InvokeClient { call_id, args };
        self.encode_and_queue(
            remote.reference,
            RemoteLane::Reliable,
            &payload,
            RateClass::Unlimited,
        )?;
        self.pending_calls
            .insert((remote.reference, call_id), PendingCall { token });
        Ok(token)
    }

    fn respond(
        &mut self,
        call: RemoteCall,
        result: Result<RemoteArgs, String>,
    ) -> Result<(), RemoteError> {
        let (remote, call_id) = self
            .pending_invocations
            .remove(&call)
            .ok_or(RemoteError::UnknownCall(call.get()))?;
        match result {
            Ok(values) => {
                let payload = RemotePayload::InvokeSuccess { call_id, values };
                match self.encode_and_queue(
                    remote,
                    RemoteLane::Reliable,
                    &payload,
                    RateClass::Unlimited,
                ) {
                    Ok(_) => Ok(()),
                    // A return tuple that cannot fit is surfaced to the
                    // caller as a remote error, per section 3.11.
                    Err(RemoteError::PayloadTooLarge { .. }) => {
                        let payload = RemotePayload::InvokeError {
                            call_id,
                            message: "remote function result exceeds the payload limit".to_owned(),
                        };
                        self.encode_and_queue(
                            remote,
                            RemoteLane::Reliable,
                            &payload,
                            RateClass::Unlimited,
                        )?;
                        Ok(())
                    }
                    Err(error) => Err(error),
                }
            }
            Err(message) => {
                let payload = RemotePayload::InvokeError { call_id, message };
                self.encode_and_queue(
                    remote,
                    RemoteLane::Reliable,
                    &payload,
                    RateClass::Unlimited,
                )?;
                Ok(())
            }
        }
    }

    fn set_event_handler(
        &mut self,
        remote: RemoteInstance,
        connected: bool,
    ) -> Result<(), RemoteError> {
        if connected {
            self.event_handlers.insert(remote.reference);
            let mut keys: Vec<(Ref, Option<i64>)> = self
                .event_queues
                .keys()
                .filter(|(reference, _)| *reference == remote.reference)
                .copied()
                .collect();
            keys.sort_by_key(|(_, sender)| sender.unwrap_or(i64::MIN));
            for key in keys {
                if let Some(mut queue) = self.event_queues.remove(&key) {
                    for (item, _) in queue.take() {
                        self.deliveries.push(RemoteDelivery::Event {
                            remote: key.0,
                            sender: key.1,
                            reliable: item.reliable,
                            args: item.args,
                        });
                    }
                }
            }
        } else {
            self.event_handlers.remove(&remote.reference);
        }
        Ok(())
    }

    fn set_function_ready(
        &mut self,
        remote: RemoteInstance,
        ready: bool,
    ) -> Result<(), RemoteError> {
        if ready {
            self.function_ready.insert(remote.reference);
            let mut keys: Vec<(Ref, Option<i64>)> = self
                .invocation_queues
                .keys()
                .filter(|(reference, _)| *reference == remote.reference)
                .copied()
                .collect();
            keys.sort_by_key(|(_, sender)| sender.unwrap_or(i64::MIN));
            for key in keys {
                if let Some(mut queue) = self.invocation_queues.remove(&key) {
                    for (item, _) in queue.take() {
                        self.start_invocation(key.0, key.1, item.call_id, item.args);
                    }
                }
            }
        } else {
            self.function_ready.remove(&remote.reference);
        }
        Ok(())
    }

    fn take_events(&mut self) -> Vec<RemoteDelivery> {
        RemoteService::take_events(self)
    }

    fn take_warnings(&mut self) -> Vec<RemoteWarning> {
        RemoteService::take_warnings(self)
    }
}

impl RemoteService {
    /// Fires a remote event at the server. See [`RemoteBoundary`].
    pub fn fire_server(
        &mut self,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<(), RemoteError> {
        RemoteBoundary::fire_server(self, remote, args)
    }

    /// Fires a remote event at one client. See [`RemoteBoundary`].
    pub fn fire_client(
        &mut self,
        player: Ref,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<(), RemoteError> {
        RemoteBoundary::fire_client(self, player, remote, args)
    }

    /// Fires a remote event at every client. See [`RemoteBoundary`].
    pub fn fire_all_clients(
        &mut self,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<(), RemoteError> {
        RemoteBoundary::fire_all_clients(self, remote, args)
    }

    /// Invokes a server callback. See [`RemoteBoundary`].
    pub fn invoke_server(
        &mut self,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<RemoteCall, RemoteError> {
        RemoteBoundary::invoke_server(self, remote, args)
    }

    /// Invokes a client callback. See [`RemoteBoundary`].
    pub fn invoke_client(
        &mut self,
        player: Ref,
        remote: RemoteInstance,
        args: RemoteArgs,
    ) -> Result<RemoteCall, RemoteError> {
        RemoteBoundary::invoke_client(self, player, remote, args)
    }

    /// Answers an invocation. See [`RemoteBoundary`].
    pub fn respond(
        &mut self,
        call: RemoteCall,
        result: Result<RemoteArgs, String>,
    ) -> Result<(), RemoteError> {
        RemoteBoundary::respond(self, call, result)
    }

    /// Registers a remote-event handler. See [`RemoteBoundary`].
    pub fn set_event_handler(
        &mut self,
        remote: RemoteInstance,
        connected: bool,
    ) -> Result<(), RemoteError> {
        RemoteBoundary::set_event_handler(self, remote, connected)
    }

    /// Marks a remote function callback present or absent.
    pub fn set_function_ready(
        &mut self,
        remote: RemoteInstance,
        ready: bool,
    ) -> Result<(), RemoteError> {
        RemoteBoundary::set_function_ready(self, remote, ready)
    }
}

impl fmt::Debug for RemoteService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteService")
            .field("role", &self.role)
            .field("enabled", &self.is_enabled())
            .field("event_handlers", &self.event_handlers.len())
            .field("function_ready", &self.function_ready.len())
            .field("event_queues", &self.event_queues.len())
            .field("invocation_queues", &self.invocation_queues.len())
            .field("pending_calls", &self.pending_calls.len())
            .field("pending_invocations", &self.pending_invocations.len())
            .field("outgoing_events", &self.outgoing_events.len())
            .field("outgoing_functions", &self.outgoing_functions.len())
            .field("outgoing_unreliable", &self.outgoing_unreliable.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use rbx_variant::Ref;

    use super::*;
    use crate::roblox::join::{JoinSchema, SchemaClass, SchemaEvent, SchemaEventArg, WireType};
    use crate::roblox::messages::Referent;
    use crate::roblox::remote::{
        DefaultInstanceMap, RemoteCodec, RemoteGraph, RemoteValue, with_remote_events,
    };

    fn schema() -> JoinSchema {
        let tuple = SchemaEventArg::new(WireType::TUPLE, 0);
        let schema = JoinSchema::new(vec![SchemaClass::new("RemoteEvent").with_events(vec![
            SchemaEvent::new("OnRemoteServerEvent", vec![tuple.clone()]),
            SchemaEvent::new("OnClientEvent", vec![tuple]),
        ])])
        .unwrap();
        with_remote_events(schema).unwrap()
    }

    fn body(codec: &mut RemoteCodec, schema: &JoinSchema, instance: u32) -> Vec<u8> {
        let remote = Referent { peer: 1, instance };
        codec
            .encode(
                schema,
                super::RemoteRole::Client,
                RemoteLane::Reliable,
                remote,
                &RemotePayload::Event(RemoteArgs::plain(vec![RemoteValue::Number(1.0)])),
                &DefaultInstanceMap::new(1),
                &RemoteLimits::default(),
            )
            .unwrap()
    }

    #[test]
    fn missing_handler_queue_keeps_256_and_drops_the_newest() {
        let schema = schema();
        let mut service = RemoteService::new(RemoteRole::Server, RemoteLimits::default());
        service.enable(schema.clone(), Box::new(DefaultInstanceMap::new(1)), None);
        let mut codec = RemoteCodec::new();
        let body = body(&mut codec, &schema, 42);
        for _ in 0..257 {
            service
                .receive_item(Reliability::ReliableOrdered, Some(9), &body)
                .unwrap();
        }
        assert_eq!(service.event_queues.len(), 1);
        let warnings = service.take_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(matches!(
            warnings[0],
            RemoteWarning::EventDiscarded {
                reason: DiscardReason::QueueFull,
                ..
            }
        ));
        service
            .set_event_handler(
                RemoteInstance::new(Ref::new(42).unwrap(), RemoteKind::Event),
                true,
            )
            .unwrap();
        assert_eq!(service.take_events().len(), 256);
    }

    #[test]
    fn reliable_rate_excess_stays_queued_in_order() {
        let schema = schema();
        let limits = RemoteLimits {
            messages_per_second: 1,
            message_burst: 1,
            ..RemoteLimits::default()
        };
        let mut service = RemoteService::new(RemoteRole::Client, limits);
        service.enable(schema, Box::new(DefaultInstanceMap::new(1)), None);
        let remote = RemoteInstance::new(Ref::new(42).unwrap(), RemoteKind::Event);
        let one = RemoteArgs::plain(vec![RemoteValue::Number(1.0)]);
        let two = RemoteArgs::plain(vec![RemoteValue::Number(2.0)]);
        service.fire_server(remote, one.clone()).unwrap();
        service.fire_server(remote, two.clone()).unwrap();
        assert_eq!(service.take_outgoing(0).len(), 1);
        // One token refills after 1,000 ms.
        assert!(service.take_outgoing(999).is_empty());
        assert_eq!(service.take_outgoing(1_000).len(), 1);
    }

    #[test]
    fn unreliable_rate_excess_is_dropped() {
        let schema = schema();
        let limits = RemoteLimits {
            messages_per_second: 1,
            message_burst: 1,
            ..RemoteLimits::default()
        };
        let mut service = RemoteService::new(RemoteRole::Client, limits);
        service.enable(schema, Box::new(DefaultInstanceMap::new(1)), None);
        let remote = RemoteInstance::new(Ref::new(43).unwrap(), RemoteKind::UnreliableEvent);
        service
            .fire_server(remote, RemoteArgs::plain(vec![RemoteValue::Number(1.0)]))
            .unwrap();
        service
            .fire_server(remote, RemoteArgs::plain(vec![RemoteValue::Number(2.0)]))
            .unwrap();
        assert_eq!(service.take_outgoing(0).len(), 1);
        let warnings = service.take_warnings();
        assert!(matches!(
            warnings.as_slice(),
            [RemoteWarning::EventDiscarded {
                reason: DiscardReason::RateLimited,
                ..
            }]
        ));
    }

    #[test]
    fn nil_table_keys_and_deep_nesting_are_typed() {
        let schema = schema();
        let mut service = RemoteService::new(RemoteRole::Client, RemoteLimits::default());
        service.enable(schema, Box::new(DefaultInstanceMap::new(1)), None);
        let remote = RemoteInstance::new(Ref::new(42).unwrap(), RemoteKind::Event);

        let mut graph = RemoteGraph::new();
        let table = graph.new_table();
        graph
            .insert(
                table,
                RemoteValue::String(b"next".to_vec()),
                RemoteValue::Table(table),
            )
            .unwrap();
        let args = RemoteArgs {
            graph,
            values: vec![RemoteValue::Table(table)],
        };
        assert_eq!(
            service.fire_server(remote, args).unwrap_err(),
            RemoteError::CyclicTable
        );
    }
}
