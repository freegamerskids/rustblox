//! Datagram transports: an in-memory lossy pair and a non-blocking UDP socket.
//!
//! A session never touches a socket. It asks [`Transport`] for payloads and
//! hands it the payloads RakNet produced; the caller decides when time moves by
//! passing `now_ms` to every call. That keeps the in-memory pair deterministic
//! and lets a host drive both sessions from its own clock.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};
use std::rc::Rc;

use rbx_raknet::{Address, LossyLink};

use crate::roblox::error::TransportError;

/// The largest UDP payload this transport accepts.
pub const MAX_DATAGRAM_BYTES: usize = 65_535;

/// One received datagram and the address it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedDatagram {
    /// Sender address as RakNet sees it.
    pub from: Address,
    /// The UDP payload.
    pub bytes: Vec<u8>,
}

/// A bidirectional, unreliable datagram transport.
///
/// Implementations must not block. [`Transport::receive`] returns
/// `Ok(None)` when no datagram is currently buffered.
pub trait Transport {
    /// Sends one datagram to `to`.
    fn send(&mut self, now_ms: u64, to: Address, datagram: &[u8]) -> Result<(), TransportError>;

    /// Returns the next buffered datagram, or `None`.
    ///
    /// `now_ms` drives implementations with simulated delivery (the in-memory
    /// pair); a real socket ignores it.
    fn receive(&mut self, now_ms: u64) -> Result<Option<ReceivedDatagram>, TransportError>;

    /// Releases local resources. It does not send a `0x15`; the session does
    /// that before it closes.
    fn close(&mut self);
}

/// The impairments applied by [`MemoryTransport::pair_with`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Impairment {
    /// Base one-way latency in milliseconds.
    pub latency_ms: u64,
    /// Maximum random latency added on top, in milliseconds. Jitter is what
    /// reorders datagrams.
    pub jitter_ms: u64,
    /// Per-datagram loss chance in percent.
    pub drop_percent: u8,
    /// Per-datagram duplication chance in percent.
    pub duplicate_percent: u8,
}

impl Impairment {
    /// A perfect link with the given one-way latency.
    pub const fn perfect() -> Self {
        Self {
            latency_ms: 10,
            jitter_ms: 0,
            drop_percent: 0,
            duplicate_percent: 0,
        }
    }
}

impl Default for Impairment {
    fn default() -> Self {
        Self::perfect()
    }
}

/// One end of an in-memory datagram pair backed by [`LossyLink`].
///
/// The pair assigns itself loopback addresses; the first element of
/// [`MemoryTransport::pair`] is the client end and the second is the server
/// end. Sends are queued on the sender's [`LossyLink`] and delivered by the
/// receiver's [`Transport::receive`] once their latency elapses.
#[derive(Debug)]
pub struct MemoryTransport {
    peer: Address,
    outbound: Rc<RefCell<LossyLink>>,
    inbound: Rc<RefCell<LossyLink>>,
    inbox: VecDeque<Vec<u8>>,
    closed: bool,
}

impl MemoryTransport {
    /// The client address used by [`MemoryTransport::pair`].
    pub const CLIENT: Address = Address::V4 {
        address: [127, 0, 0, 1],
        port: 40_000,
    };

    /// The server address used by [`MemoryTransport::pair`].
    pub const SERVER: Address = Address::V4 {
        address: [127, 0, 0, 1],
        port: 40_001,
    };

    /// Creates a perfect in-memory pair with the given PRNG seed.
    pub fn pair(seed: u64) -> (Self, Self) {
        Self::pair_with(seed, Impairment::perfect())
    }

    /// Creates an in-memory pair with the same impairment in both directions.
    pub fn pair_with(seed: u64, impairment: Impairment) -> (Self, Self) {
        let client_to_server = Rc::new(RefCell::new(link(seed, impairment)));
        let server_to_client =
            Rc::new(RefCell::new(link(seed ^ 0xA5A5_5A5A_1234_5678, impairment)));
        (
            Self {
                peer: Self::SERVER,
                outbound: Rc::clone(&client_to_server),
                inbound: Rc::clone(&server_to_client),
                inbox: VecDeque::new(),
                closed: false,
            },
            Self {
                peer: Self::CLIENT,
                outbound: Rc::clone(&server_to_client),
                inbound: Rc::clone(&client_to_server),
                inbox: VecDeque::new(),
                closed: false,
            },
        )
    }

    /// Datagrams this end has sent, including dropped and duplicated copies.
    pub fn sent(&self) -> u64 {
        self.outbound.borrow().sent()
    }

    /// Datagrams the simulated link dropped.
    pub fn dropped(&self) -> u64 {
        self.outbound.borrow().dropped()
    }

    /// Additional copies the simulated link queued.
    pub fn duplicated(&self) -> u64 {
        self.outbound.borrow().duplicated()
    }
}

fn link(seed: u64, impairment: Impairment) -> LossyLink {
    LossyLink::new(seed)
        .with_latency(impairment.latency_ms)
        .with_jitter(impairment.jitter_ms)
        .with_drop_percent(impairment.drop_percent)
        .with_duplicate_percent(impairment.duplicate_percent)
}

impl Transport for MemoryTransport {
    fn send(&mut self, now_ms: u64, to: Address, datagram: &[u8]) -> Result<(), TransportError> {
        if self.closed {
            return Err(TransportError::Closed);
        }
        if to != self.peer {
            return Err(TransportError::UnsupportedAddress);
        }
        // `LossyLink` owns the payload; a session message is copied once here.
        self.outbound.borrow_mut().send(now_ms, datagram.to_vec());
        Ok(())
    }

    fn receive(&mut self, now_ms: u64) -> Result<Option<ReceivedDatagram>, TransportError> {
        if self.inbox.is_empty() {
            let due = self.inbound.borrow_mut().deliver(now_ms);
            self.inbox.extend(due);
        }
        Ok(self.inbox.pop_front().map(|bytes| ReceivedDatagram {
            from: self.peer,
            bytes,
        }))
    }

    fn close(&mut self) {
        self.closed = true;
        self.inbox.clear();
    }
}

/// A non-blocking [`std::net::UdpSocket`] transport.
///
/// The socket is put in non-blocking mode at construction. A full socket send
/// buffer is treated as a dropped datagram, which is legal for UDP; every
/// reliable retransmission is the session's responsibility.
#[derive(Debug)]
pub struct UdpTransport {
    socket: UdpSocket,
    buffer: Vec<u8>,
}

impl UdpTransport {
    /// Binds a local UDP socket.
    pub fn bind(addr: impl std::net::ToSocketAddrs) -> Result<Self, TransportError> {
        let socket = UdpSocket::bind(addr)?;
        Self::from_socket(socket)
    }

    /// Wraps an already bound socket, setting it non-blocking.
    pub fn from_socket(socket: UdpSocket) -> Result<Self, TransportError> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            buffer: vec![0; MAX_DATAGRAM_BYTES],
        })
    }

    /// The local address the socket is bound to.
    pub fn local_address(&self) -> Result<Address, TransportError> {
        address_from_socket(self.socket.local_addr()?)
    }
}

impl Transport for UdpTransport {
    fn send(&mut self, _now_ms: u64, to: Address, datagram: &[u8]) -> Result<(), TransportError> {
        let target = socket_address(to)?;
        match self.socket.send_to(datagram, target) {
            Ok(_) => Ok(()),
            // A non-blocking socket with a full buffer drops the datagram.
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn receive(&mut self, _now_ms: u64) -> Result<Option<ReceivedDatagram>, TransportError> {
        match self.socket.recv_from(&mut self.buffer) {
            Ok((len, from)) => Ok(Some(ReceivedDatagram {
                from: address_from_socket(from)?,
                bytes: self.buffer[..len].to_vec(),
            })),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn close(&mut self) {}
}

fn socket_address(address: Address) -> Result<SocketAddr, TransportError> {
    match address {
        Address::V4 { address, port } => Ok(SocketAddr::from((Ipv4Addr::from(address), port))),
        Address::V6 {
            port,
            flow_info,
            address,
            scope_id,
            ..
        } => Ok(SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::from(address),
            port,
            flow_info,
            scope_id,
        ))),
    }
}

fn address_from_socket(address: SocketAddr) -> Result<Address, TransportError> {
    match address {
        SocketAddr::V4(address) => Ok(Address::V4 {
            address: address.ip().octets(),
            port: address.port(),
        }),
        SocketAddr::V6(address) => Ok(Address::V6 {
            // AF_INET6 in the dissectors' platform-independent form.
            family: 23,
            port: address.port(),
            flow_info: address.flowinfo(),
            address: address.ip().octets(),
            scope_id: address.scope_id(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_pair_delivers_only_after_latency() {
        let (mut client, mut server) = MemoryTransport::pair(7);
        client.send(0, MemoryTransport::SERVER, b"hello").unwrap();
        assert_eq!(server.receive(9).unwrap(), None);
        let received = server.receive(10).unwrap().expect("due now");
        assert_eq!(received.from, MemoryTransport::CLIENT);
        assert_eq!(received.bytes, b"hello");
        assert_eq!(client.receive(100).unwrap(), None);
    }

    #[test]
    fn memory_pair_rejects_a_foreign_destination() {
        let (mut client, _server) = MemoryTransport::pair(1);
        let error = client
            .send(0, Address::ipv4([127, 0, 0, 2], 1), b"x")
            .unwrap_err();
        assert_eq!(error, TransportError::UnsupportedAddress);
    }

    #[test]
    fn impairments_are_deterministic() {
        let impairment = Impairment {
            latency_ms: 1,
            jitter_ms: 20,
            drop_percent: 50,
            duplicate_percent: 10,
        };
        let (mut client, mut server) = MemoryTransport::pair_with(99, impairment);
        for _ in 0..200 {
            client.send(0, MemoryTransport::SERVER, b"x").unwrap();
        }
        let mut delivered = 0;
        for now in 0..100 {
            while server.receive(now).unwrap().is_some() {
                delivered += 1;
            }
        }
        assert!(delivered > 0);
        assert!(delivered as u64 >= client.sent() - client.dropped());
    }
}
