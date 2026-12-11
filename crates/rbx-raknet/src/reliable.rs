//! Receive-side reliability: the 512-entry duplicate window, per-channel
//! ordering/sequencing state and split-message reassembly.

use std::collections::BTreeMap;

use crate::Limits;
use crate::datagram::{Reliability, SEQUENCE_MASK, SplitHeader, sequence_after};
use crate::error::{Error, Result};

/// The reliable receive window size from the transport spec.
pub const RELIABLE_WINDOW: u32 = 512;

/// A 512-entry sliding duplicate window over 24-bit reliable indices.
///
/// A frame is accepted the first time its index enters the window. A later
/// copy with the same index is a duplicate and is reported as such. Indices
/// that fall behind the window are too old to matter: they are either already
/// delivered or superseded by a retransmission carrying a fresh index.
#[derive(Debug, Clone)]
pub struct ReliableWindow {
    base: u32,
    bits: [u64; 8],
}

impl Default for ReliableWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl ReliableWindow {
    /// An empty window starting at index zero.
    pub fn new() -> Self {
        Self {
            base: 0,
            bits: [0; 8],
        }
    }

    /// The current window base.
    pub fn base(&self) -> u32 {
        self.base
    }

    /// Accepts `index` when it has not been seen in the window.
    pub fn accept(&mut self, index: u32) -> bool {
        let index = index & SEQUENCE_MASK;
        let distance = index.wrapping_sub(self.base) & SEQUENCE_MASK;
        if distance < RELIABLE_WINDOW {
            let word = (distance / 64) as usize;
            let bit = 1u64 << (distance % 64);
            if self.bits[word] & bit != 0 {
                return false;
            }
            self.bits[word] |= bit;
            return true;
        }
        if distance >= 1 << 23 {
            // Behind the window: stale or already delivered.
            return false;
        }
        // Ahead of the window: drop the history and start a new window here.
        self.base = index;
        self.bits = [0; 8];
        self.bits[0] = 1;
        true
    }
}

/// One message handed to the ordering stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingMessage {
    /// Reliability class carried by the frame or split message.
    pub reliability: Reliability,
    /// Ordering index (used by [`Reliability::ReliableOrdered`]).
    pub ordering_index: u32,
    /// Sequencing index (used by sequenced classes).
    pub sequencing_index: u32,
    /// Ordering channel, always `0..=31`.
    pub channel: u8,
    /// Complete message payload after split reassembly.
    pub payload: Vec<u8>,
}

/// Metadata shared by every fragment of one split message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FragmentMeta {
    /// Reliability class shared by the fragments.
    pub reliability: Reliability,
    /// Ordering index shared by the fragments.
    pub ordering_index: u32,
    /// Sequencing index shared by the fragments.
    pub sequencing_index: u32,
    /// Ordering channel shared by the fragments.
    pub channel: u8,
}

/// A reassembled split message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reassembled {
    /// Reliability class shared by all fragments.
    pub reliability: Reliability,
    /// Ordering index shared by all fragments.
    pub ordering_index: u32,
    /// Sequencing index shared by all fragments.
    pub sequencing_index: u32,
    /// Ordering channel shared by all fragments.
    pub channel: u8,
    /// Concatenated payload in fragment order.
    pub payload: Vec<u8>,
}

impl Reassembled {
    /// Converts the split result into the ordering stage's input.
    pub fn into_message(self) -> IncomingMessage {
        IncomingMessage {
            reliability: self.reliability,
            ordering_index: self.ordering_index,
            sequencing_index: self.sequencing_index,
            channel: self.channel,
            payload: self.payload,
        }
    }
}

/// Per-channel ordered and sequenced delivery state.
///
/// Ordered messages wait in a bounded per-channel map until every earlier
/// index has arrived. Sequenced messages are delivered immediately when their
/// sequencing index is newer than the channel watermark.
#[derive(Debug, Clone)]
pub struct OrderingState {
    next_ordered: [u32; 32],
    highest_sequenced: [u32; 32],
    has_sequenced: [bool; 32],
    buffered: Vec<BTreeMap<u32, IncomingMessage>>,
    buffered_bytes: usize,
    limits: Limits,
}

impl OrderingState {
    /// Creates empty channel state.
    pub fn new(limits: Limits) -> Self {
        Self {
            next_ordered: [0; 32],
            highest_sequenced: [0; 32],
            has_sequenced: [false; 32],
            buffered: vec![BTreeMap::new(); 32],
            buffered_bytes: 0,
            limits,
        }
    }

    /// The next ordering index a channel will deliver.
    pub fn next_ordered(&self, channel: u8) -> Option<u32> {
        self.next_ordered.get(usize::from(channel)).copied()
    }

    /// The highest sequencing index delivered on a channel.
    pub fn highest_sequenced(&self, channel: u8) -> Option<u32> {
        let channel = usize::from(channel);
        self.has_sequenced
            .get(channel)
            .copied()
            .unwrap_or(false)
            .then(|| self.highest_sequenced[channel])
    }

    /// Bytes currently held in reorder buffers.
    pub fn buffered_bytes(&self) -> usize {
        self.buffered_bytes
    }

    /// Applies ordering/sequencing rules and returns every message now ready.
    pub fn accept(&mut self, message: IncomingMessage) -> Result<Vec<IncomingMessage>> {
        let channel = usize::from(message.channel);
        if channel >= 32 {
            return Err(Error::InvalidChannel(message.channel));
        }
        if message.reliability.is_sequenced() {
            if self.has_sequenced[channel]
                && !sequence_after(message.sequencing_index, self.highest_sequenced[channel])
            {
                return Ok(Vec::new());
            }
            self.has_sequenced[channel] = true;
            self.highest_sequenced[channel] = message.sequencing_index & SEQUENCE_MASK;
            return Ok(vec![message]);
        }
        if !message.reliability.uses_ordering_buffer() {
            return Ok(vec![message]);
        }

        let next = self.next_ordered[channel];
        if message.ordering_index == next {
            let mut delivered = vec![message];
            self.next_ordered[channel] = (next + 1) & SEQUENCE_MASK;
            self.drain(channel, &mut delivered);
            return Ok(delivered);
        }
        if !sequence_after(message.ordering_index, next) {
            // Duplicate or stale retransmission.
            return Ok(Vec::new());
        }
        if self.buffered[channel].contains_key(&message.ordering_index) {
            return Ok(Vec::new());
        }
        if self.buffered[channel].len() >= self.limits.max_ordered_frames_per_channel {
            return Err(Error::LimitExceeded {
                what: "reordered frames per channel",
                limit: self.limits.max_ordered_frames_per_channel,
            });
        }
        if self.buffered_bytes + message.payload.len() > self.limits.max_pending_bytes {
            return Err(Error::LimitExceeded {
                what: "pending reordered bytes",
                limit: self.limits.max_pending_bytes,
            });
        }
        self.buffered_bytes += message.payload.len();
        self.buffered[channel].insert(message.ordering_index, message);
        Ok(Vec::new())
    }

    fn drain(&mut self, channel: usize, delivered: &mut Vec<IncomingMessage>) {
        loop {
            let next = self.next_ordered[channel];
            let Some(message) = self.buffered[channel].remove(&next) else {
                break;
            };
            self.buffered_bytes = self.buffered_bytes.saturating_sub(message.payload.len());
            delivered.push(message);
            self.next_ordered[channel] = (next + 1) & SEQUENCE_MASK;
        }
    }
}

#[derive(Debug)]
struct SplitBuffer {
    count: u32,
    reliability: Reliability,
    ordering_index: u32,
    sequencing_index: u32,
    channel: u8,
    fragments: BTreeMap<u32, Vec<u8>>,
    total_bytes: usize,
    first_seen_ms: u64,
}

/// Bounded split-message reassembly keyed by `split_id`.
#[derive(Debug)]
pub struct Reassembler {
    buffers: BTreeMap<u16, SplitBuffer>,
    total_bytes: usize,
    limits: Limits,
}

impl Reassembler {
    /// Creates an empty reassembler.
    pub fn new(limits: Limits) -> Self {
        Self {
            buffers: BTreeMap::new(),
            total_bytes: 0,
            limits,
        }
    }

    /// Number of split messages currently buffered.
    pub fn len(&self) -> usize {
        self.buffers.len()
    }

    /// True when no split message is buffered.
    pub fn is_empty(&self) -> bool {
        self.buffers.is_empty()
    }

    /// Total bytes held across all split buffers.
    pub fn buffered_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Drops a split buffer, for example after a malformed fragment.
    pub fn discard(&mut self, id: u16) {
        if let Some(buffer) = self.buffers.remove(&id) {
            self.total_bytes = self.total_bytes.saturating_sub(buffer.total_bytes);
        }
    }

    /// Removes buffers older than the configured split timeout.
    pub fn reap(&mut self, now_ms: u64) {
        let timeout = self.limits.split_timeout_ms;
        let mut expired = Vec::new();
        for (id, buffer) in &self.buffers {
            if now_ms.saturating_sub(buffer.first_seen_ms) >= timeout {
                expired.push(*id);
            }
        }
        for id in expired {
            self.discard(id);
        }
    }

    /// Adds one fragment, returns the message once every fragment is present.
    ///
    /// Duplicate fragments are discarded. A fragment that disagrees with the
    /// first fragment of its split on reliability, ordering, sequencing or
    /// channel is rejected and the whole buffer is dropped.
    pub fn push(
        &mut self,
        split: SplitHeader,
        meta: FragmentMeta,
        payload: &[u8],
        now_ms: u64,
    ) -> Result<Option<Reassembled>> {
        if meta.channel > 31 {
            return Err(Error::InvalidChannel(meta.channel));
        }
        if split.count == 0
            || split.index >= split.count
            || split.count as usize > self.limits.max_split_fragments
        {
            return Err(Error::InvalidSplit {
                id: split.id,
                count: split.count,
                index: split.index,
            });
        }
        if payload.is_empty() {
            return Err(Error::Malformed("empty split fragment"));
        }
        let limits = self.limits;
        if !self.buffers.contains_key(&split.id) {
            if self.buffers.len() >= limits.max_split_buffers {
                return Err(Error::LimitExceeded {
                    what: "concurrent split messages",
                    limit: limits.max_split_buffers,
                });
            }
            if payload.len() > limits.max_message_bytes {
                return Err(Error::LimitExceeded {
                    what: "message bytes",
                    limit: limits.max_message_bytes,
                });
            }
            self.buffers.insert(
                split.id,
                SplitBuffer {
                    count: split.count,
                    reliability: meta.reliability,
                    ordering_index: meta.ordering_index,
                    sequencing_index: meta.sequencing_index,
                    channel: meta.channel,
                    fragments: BTreeMap::new(),
                    total_bytes: 0,
                    first_seen_ms: now_ms,
                },
            );
        }

        let mismatch = match self.buffers.get(&split.id) {
            Some(buffer) if buffer.count != split.count => Some("fragment count"),
            Some(buffer) if buffer.reliability != meta.reliability => Some("reliability"),
            Some(buffer) if buffer.ordering_index != meta.ordering_index => Some("ordering index"),
            Some(buffer) if buffer.sequencing_index != meta.sequencing_index => {
                Some("sequencing index")
            }
            Some(buffer) if buffer.channel != meta.channel => Some("ordering channel"),
            Some(buffer) if buffer.fragments.contains_key(&split.index) => return Ok(None),
            _ => None,
        };
        if let Some(field) = mismatch {
            self.discard(split.id);
            return Err(Error::SplitMismatch(field));
        }
        if self.total_bytes + payload.len() > self.limits.max_pending_bytes {
            self.discard(split.id);
            return Err(Error::LimitExceeded {
                what: "pending split bytes",
                limit: self.limits.max_pending_bytes,
            });
        }
        let over_message_cap = self.buffers.get(&split.id).is_some_and(|buffer| {
            buffer.total_bytes + payload.len() > self.limits.max_message_bytes
        });
        if over_message_cap {
            self.discard(split.id);
            return Err(Error::LimitExceeded {
                what: "reassembled message",
                limit: self.limits.max_message_bytes,
            });
        }
        let buffer = self
            .buffers
            .get_mut(&split.id)
            .ok_or(Error::Malformed("split buffer disappeared"))?;
        buffer.total_bytes += payload.len();
        self.total_bytes += payload.len();
        buffer.fragments.insert(split.index, payload.to_vec());
        if buffer.fragments.len() != buffer.count as usize {
            return Ok(None);
        }

        let buffer = self
            .buffers
            .remove(&split.id)
            .ok_or(Error::Malformed("split buffer disappeared"))?;
        self.total_bytes = self.total_bytes.saturating_sub(buffer.total_bytes);
        let mut out = Vec::with_capacity(buffer.total_bytes);
        for index in 0..buffer.count {
            let fragment = buffer
                .fragments
                .get(&index)
                .ok_or(Error::Malformed("split fragment hole after completion"))?;
            out.extend_from_slice(fragment);
        }
        Ok(Some(Reassembled {
            reliability: buffer.reliability,
            ordering_index: buffer.ordering_index,
            sequencing_index: buffer.sequencing_index,
            channel: buffer.channel,
            payload: out,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datagram::Reliability;

    fn message(
        reliability: Reliability,
        ordering: u32,
        sequencing: u32,
        payload: &[u8],
    ) -> IncomingMessage {
        IncomingMessage {
            reliability,
            ordering_index: ordering,
            sequencing_index: sequencing,
            channel: 0,
            payload: payload.to_vec(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_fragment(
        reassembler: &mut Reassembler,
        split: SplitHeader,
        reliability: Reliability,
        ordering_index: u32,
        sequencing_index: u32,
        channel: u8,
        payload: &[u8],
        now_ms: u64,
    ) -> Result<Option<Reassembled>> {
        reassembler.push(
            split,
            FragmentMeta {
                reliability,
                ordering_index,
                sequencing_index,
                channel,
            },
            payload,
            now_ms,
        )
    }

    #[test]
    fn reliable_window_accepts_once() {
        let mut window = ReliableWindow::new();
        assert!(window.accept(0));
        assert!(!window.accept(0));
        assert!(window.accept(1));
        assert!(!window.accept(1));
        assert!(window.accept(500));
        assert!(!window.accept(500));
        // Too old after moving ahead.
        assert!(!window.accept(1));
        assert!(window.accept(501));
        // Far ahead resets the window.
        assert!(window.accept(10_000));
        assert!(!window.accept(10_000));
        assert!(!window.accept(9_999));
    }

    #[test]
    fn ordered_delivery_waits_for_gaps() {
        let mut state = OrderingState::new(Limits::DEFAULT);
        assert!(
            state
                .accept(message(Reliability::ReliableOrdered, 1, 0, b"b"))
                .unwrap()
                .is_empty()
        );
        assert!(
            state
                .accept(message(Reliability::ReliableOrdered, 2, 0, b"c"))
                .unwrap()
                .is_empty()
        );
        let delivered = state
            .accept(message(Reliability::ReliableOrdered, 0, 0, b"a"))
            .unwrap();
        assert_eq!(delivered.len(), 3);
        assert_eq!(delivered[0].payload, b"a");
        assert_eq!(delivered[1].payload, b"b");
        assert_eq!(delivered[2].payload, b"c");
        assert_eq!(state.next_ordered(0), Some(3));
        // Duplicate is dropped.
        assert!(
            state
                .accept(message(Reliability::ReliableOrdered, 0, 0, b"a"))
                .unwrap()
                .is_empty()
        );
        assert!(
            state
                .accept(message(Reliability::ReliableOrdered, 1, 0, b"b"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn sequenced_keeps_newest() {
        let mut state = OrderingState::new(Limits::DEFAULT);
        assert_eq!(
            state
                .accept(message(Reliability::ReliableSequenced, 0, 5, b"5"))
                .unwrap()
                .len(),
            1
        );
        assert!(
            state
                .accept(message(Reliability::ReliableSequenced, 0, 4, b"4"))
                .unwrap()
                .is_empty()
        );
        assert!(
            state
                .accept(message(Reliability::ReliableSequenced, 0, 5, b"5"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            state
                .accept(message(Reliability::ReliableSequenced, 0, 6, b"6"))
                .unwrap()
                .len(),
            1
        );
        assert_eq!(state.highest_sequenced(0), Some(6));
    }

    #[test]
    fn unordered_delivers_immediately() {
        let mut state = OrderingState::new(Limits::DEFAULT);
        assert_eq!(
            state
                .accept(message(Reliability::Reliable, 0, 0, b"x"))
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            state
                .accept(message(Reliability::Unreliable, 0, 0, b"y"))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn ordering_buffer_is_bounded() {
        let limits = Limits {
            max_ordered_frames_per_channel: 2,
            ..Limits::DEFAULT
        };
        let mut state = OrderingState::new(limits);
        assert!(
            state
                .accept(message(Reliability::ReliableOrdered, 1, 0, b"a"))
                .unwrap()
                .is_empty()
        );
        assert!(
            state
                .accept(message(Reliability::ReliableOrdered, 2, 0, b"b"))
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            state.accept(message(Reliability::ReliableOrdered, 3, 0, b"c")),
            Err(Error::LimitExceeded { .. })
        ));
    }

    #[test]
    fn split_reassembly_waits_for_all_fragments() {
        let mut reassembler = Reassembler::new(Limits::DEFAULT);
        let split = SplitHeader {
            count: 2,
            id: 1,
            index: 1,
        };
        assert!(
            push_fragment(
                &mut reassembler,
                split,
                Reliability::ReliableOrdered,
                7,
                0,
                0,
                &[0x00],
                0
            )
            .unwrap()
            .is_none()
        );
        // Duplicate fragment is ignored.
        assert!(
            push_fragment(
                &mut reassembler,
                split,
                Reliability::ReliableOrdered,
                7,
                0,
                0,
                &[0x00],
                0
            )
            .unwrap()
            .is_none()
        );
        let split0 = SplitHeader {
            count: 2,
            id: 1,
            index: 0,
        };
        let message = push_fragment(
            &mut reassembler,
            split0,
            Reliability::ReliableOrdered,
            7,
            0,
            0,
            &[0x83],
            0,
        )
        .unwrap()
        .unwrap();
        assert_eq!(message.payload, &[0x83, 0x00]);
        assert_eq!(message.ordering_index, 7);
        assert!(reassembler.is_empty());
    }

    #[test]
    fn split_limits_and_mismatch() {
        let mut reassembler = Reassembler::new(Limits::DEFAULT);
        assert!(matches!(
            push_fragment(
                &mut reassembler,
                SplitHeader {
                    count: 2,
                    id: 1,
                    index: 2
                },
                Reliability::ReliableOrdered,
                0,
                0,
                0,
                &[1],
                0
            ),
            Err(Error::InvalidSplit { .. })
        ));
        let first = SplitHeader {
            count: 3,
            id: 2,
            index: 0,
        };
        assert!(
            push_fragment(
                &mut reassembler,
                first,
                Reliability::ReliableOrdered,
                0,
                0,
                0,
                &[1],
                0
            )
            .unwrap()
            .is_none()
        );
        let mismatch = SplitHeader {
            count: 3,
            id: 2,
            index: 1,
        };
        assert_eq!(
            push_fragment(
                &mut reassembler,
                mismatch,
                Reliability::Reliable,
                0,
                0,
                0,
                &[2],
                0
            )
            .unwrap_err(),
            Error::SplitMismatch("reliability")
        );
        assert!(reassembler.is_empty());
    }

    #[test]
    fn stale_splits_are_reaped() {
        let limits = Limits {
            split_timeout_ms: 10,
            ..Limits::DEFAULT
        };
        let mut reassembler = Reassembler::new(limits);
        let split = SplitHeader {
            count: 2,
            id: 3,
            index: 0,
        };
        push_fragment(
            &mut reassembler,
            split,
            Reliability::ReliableOrdered,
            0,
            0,
            0,
            &[1],
            0,
        )
        .unwrap();
        assert_eq!(reassembler.len(), 1);
        reassembler.reap(9);
        assert_eq!(reassembler.len(), 1);
        reassembler.reap(10);
        assert_eq!(reassembler.len(), 0);
    }

    #[test]
    fn split_buffer_count_is_bounded() {
        let limits = Limits {
            max_split_buffers: 1,
            ..Limits::DEFAULT
        };
        let mut reassembler = Reassembler::new(limits);
        push_fragment(
            &mut reassembler,
            SplitHeader {
                count: 2,
                id: 1,
                index: 0,
            },
            Reliability::ReliableOrdered,
            0,
            0,
            0,
            &[1],
            0,
        )
        .unwrap();
        assert!(matches!(
            push_fragment(
                &mut reassembler,
                SplitHeader {
                    count: 2,
                    id: 2,
                    index: 0
                },
                Reliability::ReliableOrdered,
                0,
                0,
                0,
                &[1],
                0
            ),
            Err(Error::LimitExceeded { .. })
        ));
    }
}
