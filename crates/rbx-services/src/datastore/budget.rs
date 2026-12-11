//! DataStore request budgets, throttle queues and per-key throughput windows.
//!
//! Budget state is integer arithmetic: one request costs `1_000`
//! milli-request units, a bucket's capacity is its per-minute rate times
//! `1_000`, and refills add `(rate * elapsed_ms + remainder) / 60` milli-units
//! while keeping `remainder` modulo 60. Everything uses service time.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::ServiceError;

/// Milli-request units charged by one request.
pub const REQUEST_COST: u64 = 1_000;
/// The reported budget when enforcement is off.
pub const UNLIMITED_BUDGET: u64 = 2_147_483_647;
/// The maximum entries in one throttle queue.
pub const QUEUE_LIMIT: usize = 30;

/// Whether request budgets are enforced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BudgetPolicy {
    /// Enforce request rates, queues and per-key windows.
    #[default]
    Enforce,
    /// Report the maximum budget and never throttle.
    Off,
}

/// One DataStore request family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RequestType {
    /// Standard store read.
    StandardRead,
    /// Standard store write.
    StandardWrite,
    /// Standard store listing.
    StandardList,
    /// Standard store removal.
    StandardRemove,
    /// Ordered store read.
    OrderedRead,
    /// Ordered store write.
    OrderedWrite,
    /// Ordered store listing.
    OrderedList,
    /// Ordered store removal.
    OrderedRemove,
    /// Legacy `RemoveVersionAsync` budget.
    LegacyRemoveVersion,
}

impl RequestType {
    /// Every request family in index order.
    pub const ALL: [Self; 9] = [
        Self::StandardRead,
        Self::StandardWrite,
        Self::StandardList,
        Self::StandardRemove,
        Self::OrderedRead,
        Self::OrderedWrite,
        Self::OrderedList,
        Self::OrderedRemove,
        Self::LegacyRemoveVersion,
    ];

    fn index(self) -> usize {
        match self {
            Self::StandardRead => 0,
            Self::StandardWrite => 1,
            Self::StandardList => 2,
            Self::StandardRemove => 3,
            Self::OrderedRead => 4,
            Self::OrderedWrite => 5,
            Self::OrderedList => 6,
            Self::OrderedRemove => 7,
            Self::LegacyRemoveVersion => 8,
        }
    }

    /// The default base and per-player limits from the public rate table.
    pub const fn default_limits(self) -> (u64, u64) {
        match self {
            Self::StandardRead | Self::StandardWrite | Self::StandardRemove | Self::OrderedRead => {
                (60, 40)
            }
            Self::StandardList | Self::OrderedList => (5, 2),
            Self::OrderedWrite | Self::OrderedRemove => (30, 5),
            Self::LegacyRemoveVersion => (5, 2),
        }
    }

    /// The throttle queue class, when this family has one.
    fn queue_class(self) -> Option<QueueClass> {
        match self {
            Self::StandardRead => Some(QueueClass::Get),
            Self::StandardWrite => Some(QueueClass::Set),
            Self::OrderedRead => Some(QueueClass::OrderedGet),
            Self::OrderedWrite => Some(QueueClass::OrderedSet),
            _ => None,
        }
    }

    /// Maps a legacy `Enum.DataStoreRequestType` name to a budget family.
    ///
    /// `UpdateAsync` and `OnUpdate` need the smaller of read and write and are
    /// handled by [`BudgetSet::budget_for`].
    pub fn from_legacy_name(name: &str) -> Option<Self> {
        Some(match name {
            "GetAsync" | "GetVersionAsync" => Self::StandardRead,
            "SetIncrementAsync" => Self::StandardWrite,
            "GetSortedAsync" => Self::OrderedList,
            "SetIncrementSortedAsync" => Self::OrderedWrite,
            "ListAsync" => Self::StandardList,
            "RemoveVersionAsync" => Self::LegacyRemoveVersion,
            "StandardRead" => Self::StandardRead,
            "StandardWrite" => Self::StandardWrite,
            "StandardList" => Self::StandardList,
            "StandardRemove" => Self::StandardRemove,
            "OrderedRead" => Self::OrderedRead,
            "OrderedWrite" => Self::OrderedWrite,
            "OrderedList" => Self::OrderedList,
            "OrderedRemove" => Self::OrderedRemove,
            _ => return None,
        })
    }

    /// The read half of `UpdateAsync`, if this is a store family.
    pub fn update_read(ordered: bool) -> Self {
        if ordered {
            Self::OrderedRead
        } else {
            Self::StandardRead
        }
    }

    /// The write half of `UpdateAsync`, if this is a store family.
    pub fn update_write(ordered: bool) -> Self {
        if ordered {
            Self::OrderedWrite
        } else {
            Self::StandardWrite
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueClass {
    Get,
    Set,
    OrderedGet,
    OrderedSet,
}

impl QueueClass {
    const ALL: [Self; 4] = [Self::Get, Self::Set, Self::OrderedGet, Self::OrderedSet];

    fn index(self) -> usize {
        match self {
            Self::Get => 0,
            Self::Set => 1,
            Self::OrderedGet => 2,
            Self::OrderedSet => 3,
        }
    }
}

/// One queued request. The shared flag is set once the budget has been
/// charged and the host may resume the suspended call.
#[derive(Debug, Clone)]
pub struct QueueTicket {
    id: u64,
    request: RequestType,
    done: Arc<AtomicBool>,
}

impl QueueTicket {
    /// The request family this ticket was queued for.
    pub fn request(&self) -> RequestType {
        self.request
    }

    /// The unique ticket number within one budget set.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Whether the budget has been charged and the call may proceed.
    pub fn is_complete(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }
}

/// The result of starting a budgeted call.
#[derive(Debug, Clone)]
pub enum CallResult<T> {
    /// The call ran (or may run) under a charged budget.
    Ready(T),
    /// The request is queued; poll the ticket, then repeat the call with the
    /// paid variant.
    Queued(QueueTicket),
}

impl<T> CallResult<T> {
    /// Returns the ready value, if the request was not queued.
    pub fn ready(self) -> Option<T> {
        match self {
            Self::Ready(value) => Some(value),
            Self::Queued(_) => None,
        }
    }
}

/// A budget acquisition failure that is not a queued wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcquireError {
    /// The request family's queue is full.
    QueueFull,
    /// The request family has no queue.
    NoQueue,
}

#[derive(Debug, Clone)]
enum PendingKind {
    Single {
        request: RequestType,
        units: u64,
    },
    UpdatePair {
        read: RequestType,
        write: RequestType,
    },
}

#[derive(Debug, Clone)]
struct Pending {
    kind: PendingKind,
    done: Arc<AtomicBool>,
}

#[derive(Debug, Clone)]
struct Bucket {
    base: u64,
    per_player: u64,
    rate: u64,
    tokens: u64,
    remainder: u64,
    last_ms: i64,
}

impl Bucket {
    fn new(base: u64, per_player: u64, players: u64, now_ms: i64) -> Self {
        let rate = base.saturating_add(per_player.saturating_mul(players));
        Self {
            base,
            per_player,
            rate,
            tokens: rate.saturating_mul(REQUEST_COST),
            remainder: 0,
            last_ms: now_ms,
        }
    }

    fn capacity(&self) -> u64 {
        self.rate.saturating_mul(REQUEST_COST)
    }

    fn set_players(&mut self, players: u64) {
        self.rate = self
            .base
            .saturating_add(self.per_player.saturating_mul(players));
    }

    fn refill(&mut self, now_ms: i64) {
        if now_ms > self.last_ms {
            let elapsed = (now_ms - self.last_ms) as u128;
            let total = u128::from(self.rate) * elapsed + u128::from(self.remainder);
            let added = total / 60;
            self.remainder = (total % 60) as u64;
            let capacity = u128::from(self.capacity());
            let tokens = u128::from(self.tokens) + added;
            self.tokens = tokens.min(capacity) as u64;
            self.last_ms = now_ms;
        } else if now_ms < self.last_ms {
            self.last_ms = now_ms;
        }
        self.tokens = self.tokens.min(self.capacity());
    }

    fn take(&mut self, units: u64) -> bool {
        let cost = units.saturating_mul(REQUEST_COST);
        if self.tokens >= cost {
            self.tokens -= cost;
            true
        } else {
            false
        }
    }

    fn refund(&mut self, units: u64) {
        self.tokens = self
            .tokens
            .saturating_add(units.saturating_mul(REQUEST_COST))
            .min(self.capacity());
    }
}

/// The nine per-server DataStore budgets and their four FIFO queues.
#[derive(Debug, Clone)]
pub struct BudgetSet {
    policy: BudgetPolicy,
    players: u64,
    buckets: [Bucket; 9],
    queues: [VecDeque<Pending>; 4],
    next_ticket: u64,
}

impl BudgetSet {
    /// Creates a full set of buckets at `now_ms`.
    pub fn new(policy: BudgetPolicy, players: u64, now_ms: i64) -> Self {
        let buckets = std::array::from_fn(|index| {
            let request = RequestType::ALL[index];
            let (base, per_player) = request.default_limits();
            Bucket::new(base, per_player, players, now_ms)
        });
        Self {
            policy,
            players,
            buckets,
            queues: std::array::from_fn(|_| VecDeque::new()),
            next_ticket: 1,
        }
    }

    /// The budget policy.
    pub fn policy(&self) -> BudgetPolicy {
        self.policy
    }

    /// The current player count used by the rate formula.
    pub fn player_count(&self) -> u64 {
        self.players
    }

    /// Changes the player count. Capacities take effect on the next refill.
    pub fn set_player_count(&mut self, players: u64) {
        self.players = players;
        for bucket in &mut self.buckets {
            bucket.set_players(players);
        }
    }

    /// Refills every bucket and services queued requests in FIFO order.
    pub fn refresh(&mut self, now_ms: i64) {
        if self.policy == BudgetPolicy::Off {
            return;
        }
        for bucket in &mut self.buckets {
            bucket.refill(now_ms);
        }
        self.service_queues();
    }

    fn service_queues(&mut self) {
        for class in QueueClass::ALL {
            let index = class.index();
            while let Some(front) = self.queues[index].front() {
                let ready = match &front.kind {
                    PendingKind::Single { request, units } => {
                        self.buckets[request.index()].tokens >= units.saturating_mul(REQUEST_COST)
                    }
                    PendingKind::UpdatePair { read, write } => {
                        self.buckets[read.index()].tokens >= REQUEST_COST
                            && self.buckets[write.index()].tokens >= REQUEST_COST
                    }
                };
                if !ready {
                    break;
                }
                let pending = self.queues[index].pop_front().expect("front exists");
                match pending.kind {
                    PendingKind::Single { request, units } => {
                        let taken = self.buckets[request.index()].take(units);
                        debug_assert!(taken);
                    }
                    PendingKind::UpdatePair { read, write } => {
                        let read_taken = self.buckets[read.index()].take(1);
                        let write_taken = self.buckets[write.index()].take(1);
                        debug_assert!(read_taken && write_taken);
                    }
                }
                pending.done.store(true, Ordering::Relaxed);
            }
        }
    }

    fn new_ticket(
        &mut self,
        request: RequestType,
        class: QueueClass,
        kind: PendingKind,
    ) -> QueueTicket {
        let id = self.next_ticket;
        self.next_ticket += 1;
        let done = Arc::new(AtomicBool::new(false));
        self.queues[class.index()].push_back(Pending {
            kind,
            done: done.clone(),
        });
        QueueTicket { id, request, done }
    }

    /// Requests one or more units of `request` at `now_ms`.
    ///
    /// Returns `Err(QueueFull)` when the relevant queue is full and
    /// `Err(NoQueue)` for list/remove families, which never wait.
    pub fn request(
        &mut self,
        now_ms: i64,
        request: RequestType,
        units: u64,
    ) -> Result<CallResult<()>, AcquireError> {
        if self.policy == BudgetPolicy::Off {
            return Ok(CallResult::Ready(()));
        }
        self.refresh(now_ms);
        if self.buckets[request.index()].take(units) {
            return Ok(CallResult::Ready(()));
        }
        let Some(class) = request.queue_class() else {
            return Err(AcquireError::NoQueue);
        };
        if self.queues[class.index()].len() >= QUEUE_LIMIT {
            return Err(AcquireError::QueueFull);
        }
        let ticket = self.new_ticket(request, class, PendingKind::Single { request, units });
        Ok(CallResult::Queued(ticket))
    }

    /// Requests the read and write halves of `UpdateAsync` once.
    ///
    /// When the read bucket has a token but the write bucket does not, the
    /// read is charged immediately and the write is queued, matching the
    /// documented budget vector. When the read is empty, a compound ticket
    /// charges both only when both are available.
    pub fn request_update(
        &mut self,
        now_ms: i64,
        ordered: bool,
    ) -> Result<CallResult<()>, AcquireError> {
        if self.policy == BudgetPolicy::Off {
            return Ok(CallResult::Ready(()));
        }
        self.refresh(now_ms);
        let read = RequestType::update_read(ordered);
        let write = RequestType::update_write(ordered);
        if self.buckets[read.index()].take(1) {
            if self.buckets[write.index()].take(1) {
                return Ok(CallResult::Ready(()));
            }
            let class = QueueClass::Set;
            let class = if ordered {
                QueueClass::OrderedSet
            } else {
                class
            };
            if self.queues[class.index()].len() >= QUEUE_LIMIT {
                self.buckets[read.index()].refund(1);
                return Err(AcquireError::QueueFull);
            }
            let ticket = self.new_ticket(
                write,
                class,
                PendingKind::Single {
                    request: write,
                    units: 1,
                },
            );
            return Ok(CallResult::Queued(ticket));
        }
        let class = if ordered {
            QueueClass::OrderedGet
        } else {
            QueueClass::Get
        };
        if self.queues[class.index()].len() >= QUEUE_LIMIT {
            return Err(AcquireError::QueueFull);
        }
        let ticket = self.new_ticket(read, class, PendingKind::UpdatePair { read, write });
        Ok(CallResult::Queued(ticket))
    }

    /// Refunds `units` of a request family, capped at its capacity.
    pub fn refund(&mut self, request: RequestType, units: u64) {
        if self.policy == BudgetPolicy::Enforce {
            self.buckets[request.index()].refund(units);
        }
    }

    /// The reported budget for one request family.
    pub fn budget_for(&mut self, now_ms: i64, request: RequestType) -> u64 {
        if self.policy == BudgetPolicy::Off {
            return UNLIMITED_BUDGET;
        }
        self.refresh(now_ms);
        match request {
            RequestType::StandardRead
            | RequestType::StandardWrite
            | RequestType::StandardList
            | RequestType::StandardRemove
            | RequestType::OrderedRead
            | RequestType::OrderedWrite
            | RequestType::OrderedList
            | RequestType::OrderedRemove
            | RequestType::LegacyRemoveVersion => {
                self.buckets[request.index()].tokens / REQUEST_COST
            }
        }
    }

    /// The smaller of the standard read and write budgets, as used by the
    /// legacy `UpdateAsync` request type.
    pub fn update_budget_for(&mut self, now_ms: i64, ordered: bool) -> u64 {
        if self.policy == BudgetPolicy::Off {
            return UNLIMITED_BUDGET;
        }
        self.refresh(now_ms);
        let read = self.buckets[RequestType::update_read(ordered).index()].tokens;
        let write = self.buckets[RequestType::update_write(ordered).index()].tokens;
        read.min(write) / REQUEST_COST
    }

    /// Replaces a modern family's base and per-player limits.
    pub fn set_limits(&mut self, request: RequestType, base: u64, per_player: u64) {
        let bucket = &mut self.buckets[request.index()];
        bucket.base = base;
        bucket.per_player = per_player;
        bucket.set_players(self.players);
        // The new capacity is applied on the next refill; clamping here keeps
        // an off-by-one-refill write from leaving the bucket over capacity.
        bucket.tokens = bucket.tokens.min(bucket.capacity());
    }

    /// The number of queued requests across all four queues.
    pub fn queued_count(&self) -> usize {
        self.queues.iter().map(VecDeque::len).sum()
    }

    /// The number of queued requests in one queue class.
    pub fn queued_in(&self, ordered: bool, write: bool) -> usize {
        let class = match (ordered, write) {
            (false, false) => QueueClass::Get,
            (false, true) => QueueClass::Set,
            (true, false) => QueueClass::OrderedGet,
            (true, true) => QueueClass::OrderedSet,
        };
        self.queues[class.index()].len()
    }
}

/// The direction of a per-key throughput window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Reads: 25 MiB per minute.
    Read,
    /// Writes: 4 MiB per minute.
    Write,
}

impl Direction {
    fn limit(self) -> u64 {
        match self {
            Self::Read => 25 * 1024 * 1024,
            Self::Write => 4 * 1024 * 1024,
        }
    }
}

/// The fully-qualified identity of one key window.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyWindowId {
    /// Data-store name.
    pub name: String,
    /// Resolved scope.
    pub scope: String,
    /// Key name.
    pub key: String,
}

/// Sliding one-minute byte windows for every key.
#[derive(Debug, Clone, Default)]
pub struct KeyWindows {
    windows: HashMap<(KeyWindowId, Direction), VecDeque<(i64, u64)>>,
}

impl KeyWindows {
    /// Creates empty windows.
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks that a request of `bytes` fits, then charges it.
    ///
    /// `bytes` is rounded up to the next 1,024 bytes; 0 counts as 1,024.
    pub fn charge(
        &mut self,
        now_ms: i64,
        id: &KeyWindowId,
        direction: Direction,
        bytes: u64,
        enforce: bool,
    ) -> Result<(), ServiceError> {
        if !enforce {
            return Ok(());
        }
        let cost = if bytes == 0 {
            1024
        } else {
            bytes.div_ceil(1024) * 1024
        };
        let entries = self.windows.entry((id.clone(), direction)).or_default();
        while let Some((time, _)) = entries.front() {
            if now_ms.saturating_sub(*time) >= 60_000 {
                entries.pop_front();
            } else {
                break;
            }
        }
        let total: u64 = entries.iter().map(|(_, charged)| *charged).sum();
        if total.saturating_add(cost) > direction.limit() {
            return Err(ServiceError::symbolic(
                "KeyThrottled",
                "The request rate exceeds the allowed maximum for the key.",
            ));
        }
        entries.push_back((now_ms, cost));
        Ok(())
    }

    /// The bytes charged in a window, for tests and diagnostics.
    pub fn charged(&self, id: &KeyWindowId, direction: Direction) -> u64 {
        self.windows
            .get(&(id.clone(), direction))
            .map(|entries| entries.iter().map(|(_, charged)| *charged).sum())
            .unwrap_or(0)
    }

    /// Drops windows whose entries have all expired.
    pub fn prune(&mut self, now_ms: i64) {
        for entries in self.windows.values_mut() {
            while let Some((time, _)) = entries.front() {
                if now_ms.saturating_sub(*time) >= 60_000 {
                    entries.pop_front();
                } else {
                    break;
                }
            }
        }
        self.windows.retain(|_, entries| !entries.is_empty());
    }
}

/// The documented rate-limit ranges for `SetRateLimitForRequestType`.
pub fn rate_limit_ranges(legacy_name: &str) -> Option<((u64, u64), (u64, u64))> {
    Some(match legacy_name {
        "GetAsync" | "SetIncrementAsync" => ((0, 60), (0, 40)),
        "GetSortedAsync" | "ListAsync" | "GetVersionAsync" | "RemoveVersionAsync" => {
            ((0, 5), (0, 2))
        }
        "SetIncrementSortedAsync" => ((0, 30), (0, 5)),
        "UpdateAsync" | "OnUpdate" => return None,
        "StandardRead" | "StandardWrite" | "StandardList" | "StandardRemove" | "OrderedRead"
        | "OrderedWrite" | "OrderedList" | "OrderedRemove" => ((0, 10_000), (0, 200)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_full_and_refills_with_integer_math() {
        let mut set = BudgetSet::new(BudgetPolicy::Enforce, 0, 0);
        assert_eq!(set.budget_for(0, RequestType::StandardRead), 60);
        for _ in 0..60 {
            assert!(matches!(
                set.request(0, RequestType::StandardRead, 1),
                Ok(CallResult::Ready(()))
            ));
        }
        assert_eq!(set.budget_for(0, RequestType::StandardRead), 0);
        assert_eq!(set.budget_for(500, RequestType::StandardRead), 0);
        assert_eq!(set.budget_for(1000, RequestType::StandardRead), 1);
    }

    #[test]
    fn rate_changes_and_player_counts_take_effect_on_refill() {
        let mut set = BudgetSet::new(BudgetPolicy::Enforce, 0, 0);
        for _ in 0..60 {
            let _ = set.request(0, RequestType::StandardRead, 1);
        }
        assert_eq!(set.budget_for(0, RequestType::StandardRead), 0);
        set.set_limits(RequestType::StandardRead, 120, 60);
        assert_eq!(set.budget_for(0, RequestType::StandardRead), 0);
        assert_eq!(set.budget_for(500, RequestType::StandardRead), 1);
        assert_eq!(set.budget_for(1000, RequestType::StandardRead), 2);
        set.set_player_count(1);
        assert_eq!(set.budget_for(1000, RequestType::StandardRead), 2);
        assert_eq!(set.budget_for(2000, RequestType::StandardRead), 5);
        // The write bucket was full and inherits the player's 40/min share.
        assert_eq!(set.budget_for(2000, RequestType::StandardWrite), 61);
    }

    #[test]
    fn queue_is_fifo_and_bounded() {
        let mut set = BudgetSet::new(BudgetPolicy::Enforce, 0, 0);
        for _ in 0..60 {
            let _ = set.request(0, RequestType::StandardRead, 1);
        }
        let mut tickets = Vec::new();
        for _ in 0..30 {
            match set.request(0, RequestType::StandardRead, 1).expect("queue") {
                CallResult::Queued(ticket) => tickets.push(ticket),
                CallResult::Ready(()) => panic!("budget should be empty"),
            }
        }
        assert_eq!(set.queued_count(), 30);
        assert!(matches!(
            set.request(0, RequestType::StandardRead, 1),
            Err(AcquireError::QueueFull)
        ));
        set.refresh(29_999);
        assert_eq!(set.queued_count(), 1);
        assert_eq!(
            tickets.iter().filter(|ticket| ticket.is_complete()).count(),
            29
        );
        assert_eq!(set.budget_for(29_999, RequestType::StandardRead), 0);
        set.refresh(30_000);
        assert!(tickets[29].is_complete());
        assert_eq!(set.queued_count(), 0);
        assert_eq!(set.budget_for(30_000, RequestType::StandardRead), 0);
    }

    #[test]
    fn list_and_remove_have_no_queue() {
        let mut set = BudgetSet::new(BudgetPolicy::Enforce, 0, 0);
        for _ in 0..5 {
            let _ = set.request(0, RequestType::StandardList, 1);
        }
        assert!(matches!(
            set.request(0, RequestType::StandardList, 1),
            Err(AcquireError::NoQueue)
        ));
    }

    #[test]
    fn update_pair_charges_read_first_then_queues_the_write() {
        let mut set = BudgetSet::new(BudgetPolicy::Enforce, 0, 0);
        set.set_limits(RequestType::StandardWrite, 0, 0);
        let ticket = match set.request_update(0, false).expect("queue") {
            CallResult::Queued(ticket) => ticket,
            CallResult::Ready(()) => panic!("write budget is zero"),
        };
        assert_eq!(set.budget_for(0, RequestType::StandardRead), 59);
        set.refresh(60_000);
        assert!(!ticket.is_complete());
        set.set_limits(RequestType::StandardWrite, 60, 0);
        set.refresh(61_000);
        assert!(ticket.is_complete());
        // Both buckets refill while the request waits; the write charge is
        // visible as a zero budget after the refill.
        assert_eq!(set.budget_for(61_000, RequestType::StandardWrite), 0);
    }

    #[test]
    fn policy_off_reports_the_maximum_and_never_queues() {
        let mut set = BudgetSet::new(BudgetPolicy::Off, 0, 0);
        for _ in 0..1_000 {
            assert!(matches!(
                set.request(0, RequestType::StandardRead, 1),
                Ok(CallResult::Ready(()))
            ));
        }
        assert_eq!(
            set.budget_for(0, RequestType::StandardRead),
            UNLIMITED_BUDGET
        );
    }

    #[test]
    fn refund_clamps_to_capacity() {
        let mut set = BudgetSet::new(BudgetPolicy::Enforce, 0, 0);
        let _ = set.request(0, RequestType::StandardWrite, 1);
        set.refund(RequestType::StandardWrite, 5);
        assert_eq!(set.budget_for(0, RequestType::StandardWrite), 60);
    }

    #[test]
    fn key_windows_round_up_and_expire() {
        let mut windows = KeyWindows::new();
        let id = KeyWindowId {
            name: "D".to_owned(),
            scope: "global".to_owned(),
            key: "k".to_owned(),
        };
        windows
            .charge(0, &id, Direction::Read, 0, true)
            .expect("charge");
        assert_eq!(windows.charged(&id, Direction::Read), 1024);
        windows
            .charge(59_999, &id, Direction::Read, 1024, true)
            .expect("charge");
        assert_eq!(windows.charged(&id, Direction::Read), 2048);
        windows
            .charge(59_999, &id, Direction::Read, 25 * 1024 * 1024, true)
            .expect_err("limit");
        // At exactly one minute the older charge is discarded.
        windows
            .charge(60_000, &id, Direction::Read, 1024, true)
            .expect("charge after expiry");
        assert_eq!(windows.charged(&id, Direction::Read), 2048);
    }
}
