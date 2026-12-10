//! The transport contract and an in-memory loopback implementation.
//!
//! The protocol is written against [`Transport`]. A reliable frame is
//! delivered exactly once and in send order while the session is open; an
//! unreliable frame may be dropped, duplicated or reordered. The loopback
//! pair satisfies the contract in memory and exposes a scripted unreliable
//! policy so tests can pin drops and reordering without a network.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::rc::Rc;

use crate::error::TransportError;

/// The delivery guarantee a frame asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reliability {
    /// Delivered exactly once and in send order while the session is open.
    ReliableOrdered,
    /// May be dropped, duplicated or delivered out of order.
    Unreliable,
}

/// One complete frame received from a transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedFrame {
    reliability: Reliability,
    bytes: Vec<u8>,
}

impl ReceivedFrame {
    /// Wraps bytes with their delivery guarantee.
    pub fn new(reliability: Reliability, bytes: Vec<u8>) -> Self {
        Self { reliability, bytes }
    }

    /// The delivery guarantee the transport applied.
    pub fn reliability(&self) -> Reliability {
        self.reliability
    }

    /// The complete frame, header included.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Consumes the frame and returns its bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// A connection that can carry prepared frames.
///
/// The network layer only calls [`Transport::send`] with complete frames; the
/// transport is responsible for its own framing below this one.
pub trait Transport {
    /// Hands one complete frame to the transport.
    fn send(&mut self, reliability: Reliability, frame: &[u8]) -> Result<(), TransportError>;

    /// Returns the next complete frame, or `None` when none is buffered.
    fn receive(&mut self) -> Result<Option<ReceivedFrame>, TransportError>;

    /// Tears the session down.
    fn close(&mut self);

    /// Whether the session can still carry frames.
    fn is_connected(&self) -> bool;
}

/// What the loopback does with one unreliable send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnreliableAction {
    /// Deliver the frame normally.
    Deliver,
    /// Discard the frame.
    Drop,
    /// Hold the frame until the next delivered unreliable frame, then deliver
    /// it after that frame.
    Defer,
}

struct Link {
    closed: bool,
}

struct Endpoint {
    outbox: Rc<RefCell<VecDeque<ReceivedFrame>>>,
    inbox: Rc<RefCell<VecDeque<ReceivedFrame>>>,
    link: Rc<RefCell<Link>>,
    policy: VecDeque<UnreliableAction>,
    deferred: VecDeque<Vec<u8>>,
}

/// One end of an in-memory connection.
///
/// Create a connected pair with [`LoopbackTransport::pair`]. Unreliable sends
/// consume a scripted action; when the script is empty every frame is
/// delivered in order.
pub struct LoopbackTransport {
    endpoint: Endpoint,
}

impl LoopbackTransport {
    /// Creates two connected endpoints.
    pub fn pair() -> (Self, Self) {
        let a_to_b = Rc::new(RefCell::new(VecDeque::new()));
        let b_to_a = Rc::new(RefCell::new(VecDeque::new()));
        let link = Rc::new(RefCell::new(Link { closed: false }));
        let a = Self {
            endpoint: Endpoint {
                outbox: Rc::clone(&a_to_b),
                inbox: Rc::clone(&b_to_a),
                link: Rc::clone(&link),
                policy: VecDeque::new(),
                deferred: VecDeque::new(),
            },
        };
        let b = Self {
            endpoint: Endpoint {
                outbox: Rc::clone(&b_to_a),
                inbox: Rc::clone(&a_to_b),
                link,
                policy: VecDeque::new(),
                deferred: VecDeque::new(),
            },
        };
        (a, b)
    }

    /// Replaces the script for this endpoint's next unreliable sends.
    ///
    /// Once the script is exhausted, unreliable sends are delivered in order.
    pub fn set_unreliable_policy(&mut self, actions: impl IntoIterator<Item = UnreliableAction>) {
        self.endpoint.policy = actions.into_iter().collect();
    }

    fn deliver(&mut self, bytes: Vec<u8>) {
        self.endpoint
            .outbox
            .borrow_mut()
            .push_back(ReceivedFrame::new(Reliability::Unreliable, bytes));
    }
}

impl fmt::Debug for LoopbackTransport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LoopbackTransport")
            .field("connected", &self.is_connected())
            .field("buffered", &self.endpoint.inbox.borrow().len())
            .finish_non_exhaustive()
    }
}

impl Transport for LoopbackTransport {
    fn send(&mut self, reliability: Reliability, frame: &[u8]) -> Result<(), TransportError> {
        if self.endpoint.link.borrow().closed {
            return Err(TransportError::Disconnected);
        }
        match reliability {
            Reliability::ReliableOrdered => {
                self.endpoint
                    .outbox
                    .borrow_mut()
                    .push_back(ReceivedFrame::new(
                        Reliability::ReliableOrdered,
                        frame.to_vec(),
                    ));
            }
            Reliability::Unreliable => {
                let action = self
                    .endpoint
                    .policy
                    .pop_front()
                    .unwrap_or(UnreliableAction::Deliver);
                match action {
                    UnreliableAction::Drop => {}
                    UnreliableAction::Defer => {
                        self.endpoint.deferred.push_back(frame.to_vec());
                    }
                    UnreliableAction::Deliver => {
                        self.deliver(frame.to_vec());
                        let deferred: Vec<Vec<u8>> = self.endpoint.deferred.drain(..).collect();
                        for bytes in deferred {
                            self.deliver(bytes);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn receive(&mut self) -> Result<Option<ReceivedFrame>, TransportError> {
        let frame = self.endpoint.inbox.borrow_mut().pop_front();
        Ok(frame)
    }

    fn close(&mut self) {
        self.endpoint.link.borrow_mut().closed = true;
    }

    fn is_connected(&self) -> bool {
        !self.endpoint.link.borrow().closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reliable_frames_keep_order() {
        let (mut sender, mut receiver) = LoopbackTransport::pair();
        sender
            .send(Reliability::ReliableOrdered, b"one")
            .expect("send one");
        sender
            .send(Reliability::ReliableOrdered, b"two")
            .expect("send two");
        assert_eq!(
            receiver
                .receive()
                .expect("receive")
                .expect("one")
                .into_bytes(),
            b"one"
        );
        assert_eq!(
            receiver
                .receive()
                .expect("receive")
                .expect("two")
                .into_bytes(),
            b"two"
        );
        assert!(receiver.receive().expect("empty").is_none());
    }

    #[test]
    fn unreliable_script_drops_and_defers() {
        use UnreliableAction::{Defer, Deliver, Drop};
        let (mut sender, mut receiver) = LoopbackTransport::pair();
        sender.set_unreliable_policy([Defer, Drop, Deliver]);
        sender
            .send(Reliability::Unreliable, b"u1")
            .expect("send u1");
        sender
            .send(Reliability::Unreliable, b"u2")
            .expect("send u2");
        sender
            .send(Reliability::Unreliable, b"u3")
            .expect("send u3");
        assert_eq!(
            receiver
                .receive()
                .expect("receive")
                .expect("u3")
                .into_bytes(),
            b"u3"
        );
        assert_eq!(
            receiver
                .receive()
                .expect("receive")
                .expect("u1")
                .into_bytes(),
            b"u1"
        );
        assert!(receiver.receive().expect("empty").is_none());
    }

    #[test]
    fn closing_one_end_disconnects_both() {
        let (mut a, b) = LoopbackTransport::pair();
        assert!(a.is_connected());
        a.close();
        assert!(!a.is_connected());
        assert!(!b.is_connected());
        assert_eq!(
            a.send(Reliability::ReliableOrdered, b"x"),
            Err(TransportError::Disconnected)
        );
    }
}
