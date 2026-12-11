//! Bounded receiver queues shared by remote events and remote functions.

use std::collections::VecDeque;

use crate::error::CodecError;
use crate::value::RemoteArgs;

/// The encoded argument tuple size in bytes at a session's negotiated minor.
pub(crate) fn payload_size(args: &RemoteArgs, minor: u16) -> Result<usize, CodecError> {
    args.encoded_len_for(minor)
}

/// A FIFO with the documented count and byte bounds.
///
/// A push that would exceed either bound is refused; the newest message is
/// dropped and the earlier ones stay queued, as the replication spec requires.
#[derive(Debug)]
pub(crate) struct BoundedQueue<T> {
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
    /// Pushes one item with its payload size. Returns `false` when the queue
    /// is full and the item was dropped.
    pub(crate) fn push(&mut self, item: T, size: usize) -> bool {
        if self.entries.len() >= crate::QUEUE_MAX_MESSAGES
            || self.bytes.saturating_add(size) > crate::QUEUE_MAX_BYTES
        {
            return false;
        }
        self.entries.push_back((item, size));
        self.bytes += size;
        true
    }

    pub(crate) fn pop_front(&mut self) -> Option<T> {
        let (item, size) = self.entries.pop_front()?;
        self.bytes -= size;
        Some(item)
    }

    #[allow(dead_code)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_are_enforced() {
        let mut queue = BoundedQueue::default();
        assert!(queue.push(1u8, 100));
        assert!(queue.push(2u8, 100));
        assert_eq!(queue.pop_front(), Some(1));
        assert_eq!(queue.pop_front(), Some(2));
        assert!(queue.pop_front().is_none());
    }

    #[test]
    fn byte_bound_rejects_the_newest() {
        let mut queue = BoundedQueue::default();
        assert!(queue.push(1u8, crate::QUEUE_MAX_BYTES));
        assert!(!queue.push(2u8, 1));
        assert_eq!(queue.pop_front(), Some(1));
    }

    #[test]
    fn count_bound_rejects_the_newest() {
        let mut queue = BoundedQueue::default();
        for index in 0..crate::QUEUE_MAX_MESSAGES {
            assert!(queue.push(index, 0));
        }
        assert!(!queue.push(usize::MAX, 0));
        assert_eq!(queue.pop_front(), Some(0));
    }
}
